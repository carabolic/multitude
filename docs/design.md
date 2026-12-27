# Multitude: core ideas and proposed design

Status: direction agreed; the core kernel (section 3) is implemented in [`multitude-core`](../crates/multitude-core), everything else is design. Background in [research.md](research.md).

## 1. The idea in one paragraph

A Multitude model is a small, analysable program that denotes one fixed dataset. A **compiler** checks it, solves
its global constraints once and emits a compact plan. **Workers** then evaluate any part of the dataset from that
plan as a pure function of position. *Solve at compile time, split at run time.*

    model.mtd -> parse/type -> analyse -> solve -> plan (small file) -> worker 0..N -> Arrow -> Parquet, CSV, ...
                                  |
                                  +-> row counts, sizes, conflicts, explain

**Models never require compiling Rust.** "Compiler" here means the `multitude` program reading a text file and writing a plan, which takes no
toolchain and should feel instant. The same prebuilt binary runs every model, by evaluating the plan in batches so that interpretation costs little per row. This is
the opposite of Myriad, which generated C++ that had to be built for every change.

## 2. The determinism contract

> The logical dataset is a function of **(model, assets, parameters, seed, semantics version)** and nothing else.

Thread count, node count, chunk size, output format, OS and CPU must not matter. File boundaries and row order may differ. This has consequences:

1. **Cell addressing.** `value = f(hash(seed, table, column, purpose), row, draw)` using a counter-based function. Names, not
   ordinals, so adding a column leaves all others unchanged. A renamed column can pin its old key.
2. **No platform maths.** Rust documents `exp`, `ln` and `sin` as [varying by platform and version](https://doc.rust-lang.org/nightly/std/primitive.f64.html). Use a vendored
   software implementation or integer tables, and ban the `std` versions by lint.
3. **Exact types by default.** Identical rows are not enough for identical *query results*: `SUM` over `DOUBLE` depends on the
   order an engine adds in. Decimals and integers are the default, and a float column that is aggregated gets a warning.
4. **A semantics version** in every model. Changing an algorithm means a new version, not a silent change of data.
5. **Golden hashes in CI**: an order-independent hash per table across x86-64/ARM64, Linux/macOS/Windows and varying parallelism.

Queries without a total order (`LIMIT` without `ORDER BY`) can still differ. That is the engine's behaviour, not ours.

## 3. The central primitives: exact quotas

Most hard requirements reduce to one question: *N rows must contain exactly these counts per category; which category is row i, and what precedes it?*
Two structures answer it, both without communication between workers.

**`Quota`: a keyed permutation over consecutive ranges.** Shuffle the row number with a bijection on `0..N`, then see which category's range it falls in.

**`QuotaTree`: when running totals are needed.** Halve the row range recursively. At each node, draw how the counts divide
between left and right from a multivariate hypergeometric distribution keyed by the node, as KaGen does. At a leaf (256 rows) shuffle the remaining classes. Every worker derives the same splits.

| Question | Gives us | Structure |
|---|---|---|
| category of row *i* | exact histograms | `Quota` |
| *j*-th row in category *c* | "pick a customer in the EU" without sorting | `Quota` |
| total before row *i* | first child ID of a parent: dense keys without holes | `QuotaTree` |
| row containing position *p* | the parent of any child, so children are generated independently | `QuotaTree` |
| overall totals | exact row counts before generating anything | both |

### Measured
One thread, 1.5 billion rows (TPC-H orders at scale factor 1000), run `cargo run --release --example speed`. Figures are from a shared cloud machine and rough.

| Operation | Time |
|---|---|
| random value for a row | 4 ns |
| permutation, either direction | 25 ns |
| category of a row, or row of a category | 25-30 ns |
| tree: scanning parents in order | 12 ns per row |
| tree: parent of a *random* child | 30 us; 12 us with a 65,536-node index; about 1 us when the index covers all leaves (1.5 M rows) |

Scans and category-based references are fast. **Random parent lookup in a very large fan-out remains slow.** Generating children in order never needs it; a
table such as "returns" that references random order items does. Options are a larger index, generating returns alongside items, or sorting lookups within a batch. Decide when a model needs it.

Open: the cost of a tree split grows with the number of classes. `Quota` does not have this problem, so classes should be limited to distinct weights.

### Aggregates
Users mean different things by "orders should sum to X", so the language makes them say which:

| Written as | Meaning | Mechanism |
|---|---|---|
| `expect sum(total) ~ X` | true on average | parameters adjusted at compile time; the likely deviation is reported |
| `ensure sum(total) = X ± 0.1%` | within tolerance | quotas over value buckets bound the total |
| `ensure sum(total) = X` | exact | a value determined by its cell is exact by quota; otherwise the amount itself is split down the tree |

`group by` variants work the same way with the group in the cell. A parent aggregate such as `order.total = sum(lineitems.price)`
is computed from its children, a bounded local job. **The hard combination** is that rule *plus* an exact global total when the price also
depends on a referenced product. This needs one column allowed to absorb the remainder. The compiler should ask for it instead of quietly approximating.

### Joint distributions
1. **Joint cells**: exact contingency tables for categorical or bucketed columns.
2. **Conditional chains**: `name given gender`, i.e. a Bayesian network. Myriad had the two-variable case.
3. **Copulas**: rank correlation between numeric columns with arbitrary marginals, one row at a time.
4. **Functional dependencies**: derived columns.

Cross-table correlation uses `Quota::select`: draw the category first, then a row within it.

Exact quotas make rows slightly dependent, as when drawing cards without replacement. For studies that need independent rows, `iid` is available and loses exact totals.

## 4. The algebra

Your Haskell intuition holds, with one correction that shapes the design.

A generator is `Gen<A> = Key -> A`. It is a lawful **functor**. It is **applicative** and **monadic** too, but if composition splits the key, the
laws hold only *in distribution*, as with QuickCheck: regrouping an expression changes concrete values. That would break our contract whenever the optimiser rewrites
something. So keys attach to **named draw sites**, not to the shape of the expression. Rewrites then preserve values exactly.

The more important choice is how much power to expose. Monadic bind hides the rest of the program inside a function, and nothing can be analysed through it:

| Level | Example | Statically visible |
|---|---|---|
| Functor | `map`, `format` | everything |
| Applicative | independent columns, records | everything |
| Selective / finite branching | `match gender { ... }`, mixtures | all branches, and the probability of each |
| Monad | arbitrary data-dependent generator | only the declared bounds |

**Proposal:** the language stops at the third level. Monadic code is an extension that must declare its type, range and cost.

Primitives are described by **capabilities** that combinators propagate:

- *support*: possible values (interval, finite set, regular language)
- *distribution*: CDF, quantile, moments
- *injective*: distinct inputs give distinct outputs, hence uniqueness
- *invertible*: find the row from the value
- *monotone*: preserves order, hence sorted output

For example, `unique` needs an injective generator over a domain of at least N values. A Feistel permutation of `0..N` mapped through an injective formatter qualifies;
a random choice from a list does not, and the compiler can say why.

Rust has no higher-kinded types, so `Functor` and `Monad` traits would be awkward and slow. The model is therefore **data**: a typed expression tree
(in the spirit of "free generators") with several interpreters: sample, analyse, explain, estimate. Laws are checked by property tests, plus statistical tests per primitive. A machine-checked
proof (Lean) is realistic for the small core of quota tree, permutation and key derivation, and is worth doing only once that core is stable.

## 5. Language and static analysis

**Recommendation: a small dedicated DSL**, with a canonical JSON form for tools. YAML would need expressions inside strings,
which gives poor errors and little editor support. Sketch, syntax open:

```
model shop version 1
param sf: decimal = 1

table customer[150_000 * sf] {
  id:     unique int  = permute(1..)
  region: enum        = quota { EU: 60%, US: 30%, APAC: 10% }
  gender: enum        = choice { f: 51%, m: 49% }
  name:   text        = match gender { f => dict("first_f"), m => dict("first_m") }
  email:  unique text = regex("[a-z]{5,12}[.][a-z]{5,12}@example[.](com|org)")
}

table order[1_500_000 * sf] {
  customer: ref customer = zipf(1.1)
  date:     date         = uniform(2024-01-01 .. 2025-12-31)
  total:    decimal(12,2) = sum(items.price)
}

table item[per order: histogram { 1..3: 50%, 4..7: 50% }] as order.items {
  price:   decimal(10,2) = lognormal(median: 40, p95: 250) in 0.50 .. 5000
  shipped: date          = order.date + days(1..14)
}

correlate customer { region ~ gender: independent }
expect avg(order.total) ~ 280 by order.customer.region
ensure count(item where price > 1000) = 0.2%
```

### What the compiler reports
`check` (errors, lints), `plan` (rows, bytes, cost, dependency graph), `explain table.column`, `fmt`, `preview`, `diff` between two models, and a language server built on the same front end.

**Row counts** are exact, since the counts are quotas. Byte sizes are estimates, best calibrated by generating a small sample.

**Conflict checking** propagates facts along the dependency graph to a fixed point, which is how transitive conflicts surface:

- intervals: `shipped > date` and `date >= X` against `shipped < X`
- cardinality: `unique` over 100 values in a 1000-row table
- keys and dependencies: a one-to-one reference to a smaller table
- probability: conditionals that contradict a stated marginal; a correlation matrix that is not valid
- aggregates: a required sum outside `[N*min, N*max]`; group counts that exceed a total
- cycles, detected between *columns* rather than tables, so self-references remain possible

Linear constraints over cells go to an LP/ILP solver at compile time, as in Hydra. The general problem is NP-hard, so **every declared property gets one of three verdicts: proved,
refuted (with the chain of reasons), or unknown.** Unknown is reported and checked on the generated data. The tool never claims soundness it has not established.

## 6. Text, semi-structured data and media

**Regular languages.** Compile the regex to a DFA and count the strings accepted from each state. This gives four things regxlar could not:
an explicit length distribution, a choice of uniform or weighted sampling, the exact number of possible strings, and a numbering of them
(`index -> string` and back). With the numbering, `unique` text is a permutation followed by a lookup. Intersection, inclusion and disjointness are decidable, so
the checker can compare formats between columns.

**Other text**, in rising cost: templates, weighted dictionaries, context-free grammars with a depth bound, and n-gram or Markov models with integer weights.

**Semi-structured.** Records, lists, optionals, tagged unions and bounded recursion as ordinary combinators, mapped to nested Arrow types and JSON.

**Images and audio.** Seeded procedural rendering in integer arithmetic keeps the contract. Neural models generally do not reproduce bit for bit across hardware, so they run *once*, offline, to
produce a content-hashed **asset pack**. The generator then selects and varies its items deterministically. To revisit when the PDGF work is available.

## 7. Extensibility

Extending Multitude must not require rebuilding it either:

- **In the language**: named, parameterised generators composed from existing ones. This should cover most needs.
- **WebAssembly plugins**, loaded at run time from a file named in the model: the standard way to add a new primitive, written in any language that targets it, portable and sandboxed. NaN bits and relaxed SIMD must be restricted to keep determinism.
- **Native Rust crates** implementing a `Primitive` trait, for embedding Multitude in another program or for contributing a built-in. The only route that involves compiling.

Every primitive evaluates batches into Arrow arrays and declares its capabilities. A shared conformance suite tests determinism, declared range and distribution.
- **Asset packs** for dictionaries, models and media, pinned by hash.

## 8. Output: format, storage and table are separate

Where data goes is **not part of the model**: the same model written as CSV on disk or as an Iceberg table on S3 is the same dataset. The target is chosen
on the command line or in a small profile file. Three independent choices, each behind its own trait:

| Layer | Question | First version | Later |
|---|---|---|---|
| **Format** | how do Arrow batches become bytes? | CSV, Parquet | JSON lines, Avro, ORC, Arrow IPC |
| **Storage** | where do the bytes go? | local disk (includes any mounted file system) | S3, GCS, Azure |
| **Table** | what makes the files one table? | plain directory | Iceberg, Delta; catalogs such as Glue |

Any format works with any storage. A table layer may restrict the format, and that is checked before generating.

**Writing in parallel.** Workers never talk to each other, but a table format needs exactly one commit. So output has two phases:

1. `write`: each part produces files with **deterministic names** (table, part, sequence) and then a small manifest with row counts, sizes and column statistics. A file becomes visible only when complete.
2. `commit`: runs once after all parts, verifies that every expected manifest exists and that row counts match the plan, then commits to the catalog. For plain files it writes a success marker.

A failed part can simply be rerun: it overwrites its own files with the same rows. The commit is the only coordination in the system, and it only handles metadata. It must also be
safe to repeat, so it records the run ID in the table and does nothing if that run was already committed.

**Adding targets without recompiling.** Common ones are built into the released binary. Others are separate programs that receive Arrow IPC on standard input, found by name on the
`PATH`, as Git does with subcommands. WebAssembly suits generators but not this job, because sinks need network access, credentials and vendor libraries.

Existing Rust libraries to evaluate: `object_store` for storage, `parquet` and `arrow-csv` for formats, and `iceberg` with its Glue catalog crate.
Local disk should go through the same storage interface from day one, so that object stores need no redesign: write once, no append, no rename.

## 9. The profiler (Oligos successor)

It reads Parquet, Arrow or a database and writes an ordinary, editable model file. Beyond Oligos: key and foreign-key discovery, fan-out histograms, functional dependencies, a dependency
network of the strongest pairs, copula parameters and inferred string formats. Sketches (HyperLogLog, KLL) keep it to one mergeable pass.

**Privacy needs an explicit stance.** Histograms and frequent values leak real data; Oligos copied catalog values straight into the spec. Suppressing rare values should be the default. Formal differential privacy is a later, separately reviewed feature.

## 10. Proposed structure and order of work

| Crate | Role |
|---|---|
| `multitude-core` | keys, RNG, deterministic maths, permutations, quotas |
| `multitude-ir` | typed model, capabilities, analysis, solver, plan |
| `multitude-lang` | parser, diagnostics, formatter, language server |
| `multitude-exec` | vectorised evaluation into Arrow, scheduling |
| `multitude-io` | formats, storage, tables (section 8) |
| `multitude-cli`, `multitude-profile` | user tools |

Distribution stays simple: `multitude gen --part 3/64` needs only the plan. Wrappers for Kubernetes, Spark or a DataFusion table provider can follow.

1. **Core kernel** (done). Keys, permutation, quotas, deterministic maths, golden values checked in CI on Linux x86-64 and ARM64, Windows and macOS.
2. **Thin slice.** A minimal language for two related tables, exact counts, Parquet and CSV. *Exit:* the `shop` model without correlations, written through the section 8 interfaces to local disk.
3. **Analysis.** Capabilities, propagation, three-valued verdicts, good error messages.
4. **Statistics.** Aggregates, joint cells, copulas. *Exit:* a TPC-H-like schema in the language, its speed compared with tpcgen-rs.
5. **Text and nested data**, then the **profiler**, then **plugins and media**.

Update streams (PDGF's change data) are deferred, but keys should reserve a version coordinate now, since adding it later would change all data.

## 11. Decisions

Agreed:

1. Exact quotas are the default; `iid` is opt-in.
2. A dedicated language, with JSON as the interchange form. Using or changing a model never involves compiling Multitude.
3. A larger scale factor need not contain the smaller one.
4. Output is bit-identical across CPU architectures and operating systems.

Open:

5. **PDGF material.** This repository is public and Apache-2.0. No closed-source PDGF code or design goes in until the right to release it is confirmed by all rights holders. Until then the design uses published ideas only.
6. **Name.** The project will be renamed and moved to a new repository, because `multitude` on crates.io is a Microsoft library. Publishing stays disabled until then.
