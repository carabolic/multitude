# Multitude: core ideas and proposed design

Status: **draft for discussion**. Nothing here is implemented. Background in [research.md](research.md).

## 1. The idea in one paragraph

A Multitude model is a small, analysable program that denotes one fixed dataset. A **compiler** checks it, solves
its global constraints once and emits a compact plan. **Workers** then evaluate any part of the dataset from that
plan as a pure function of position. *Solve at compile time, split at run time.*

    model.mtd -> parse/type -> analyse -> solve -> plan (small file) -> worker 0..N -> Arrow -> Parquet, CSV, ...
                                  |
                                  +-> row counts, sizes, conflicts, explain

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

## 3. The central primitive: the quota tree

Most hard requirements reduce to one question: *N rows must contain exactly these counts per category; which category is row i, and what precedes it?*

Take a vector of exact counts per cell (the quota). Halve the row range recursively, and at each node draw how the
counts divide between left and right from a multivariate hypergeometric distribution seeded by the node. At a leaf (about 1000
rows) shuffle the remaining cells. Every worker computes the same splits, so there is no communication and the totals are exact by construction.

| Operation | Gives us |
|---|---|
| `cell(i)` | the category of any row |
| `prefix(i)` | first child ID of parent *i*: dense foreign keys without holes |
| inverse of `prefix` | the parent of any child, so children can be generated independently |
| `select(c, j)` | the *j*-th row in category *c*: "pick a customer in the EU" without sorting |
| totals | exact row counts before generating anything |

### Evidence so far
A throwaway Rust spike (20,000,123 parents, fan-out 1 to 7, 80,000,501 children):

- Output was identical for 1, 3, 4 and 7 partitions, and quotas were met exactly.
- 2000 of 2000 random `prefix`/inverse round trips and `select` lookups were correct.
- Category assignment ran at about 215 M rows/s on one thread in sequential scan. This covers the assignment only, not values or output.
- Random access took about 80 µs uncached. **That is too slow for per-row foreign-key lookups** as is; caching the upper tree
  levels and faster hypergeometric sampling are needed, and unproven.
- Leaf counts over 3000 seeds matched theory in mean (102.26 against 102.41) and were close in variance (94.5 against 90.7).

Open: cost grows with the number of cells, and only up to 8 were tested. Thousands will need a hierarchy over cells.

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

Cross-table correlation uses `select`: draw the category first, then a row within it.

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

- **Native Rust crates** implement a `Primitive` trait: batch evaluation into Arrow arrays plus declared capabilities. A shared conformance suite tests determinism, declared range and distribution.
- **WebAssembly plugins** for users who do not want to rebuild: portable and sandboxed. NaN bits and relaxed SIMD must be restricted to keep determinism.
- **Asset packs** for dictionaries, models and media, pinned by hash.

## 8. The profiler (Oligos successor)

It reads Parquet, Arrow or a database and writes an ordinary, editable model file. Beyond Oligos: key and foreign-key discovery, fan-out histograms, functional dependencies, a dependency
network of the strongest pairs, copula parameters and inferred string formats. Sketches (HyperLogLog, KLL) keep it to one mergeable pass.

**Privacy needs an explicit stance.** Histograms and frequent values leak real data; Oligos copied catalog values straight into the spec. Suppressing rare values should be the default. Formal differential privacy is a later, separately reviewed feature.

## 9. Proposed structure and order of work

| Crate | Role |
|---|---|
| `multitude-core` | keys, RNG, deterministic maths, permutations, quota tree |
| `multitude-ir` | typed model, capabilities, analysis, solver, plan |
| `multitude-lang` | parser, diagnostics, formatter, language server |
| `multitude-exec` | vectorised evaluation, Arrow, sinks, scheduling |
| `multitude-cli`, `multitude-profile` | user tools |

Distribution stays simple: `multitude gen --part 3/64` needs only the plan. Wrappers for Kubernetes, Spark or a DataFusion table provider can follow.

1. **Core kernel.** Keys, permutation, quota tree, deterministic maths, golden hashes across platforms. *Exit:* identical hashes everywhere, and foreign-key lookup fast enough. This is where the design is most likely to fail, so it comes first.
2. **Thin slice.** A minimal language for two related tables, exact counts, Parquet and CSV. *Exit:* the `shop` model without correlations.
3. **Analysis.** Capabilities, propagation, three-valued verdicts, good error messages.
4. **Statistics.** Aggregates, joint cells, copulas. *Exit:* a TPC-H-like schema in the language, its speed compared with tpcgen-rs.
5. **Text and nested data**, then the **profiler**, then **plugins and media**.

Update streams (PDGF's change data) are deferred, but keys should reserve a version coordinate now, since adding it later would change all data.

## 10. Decisions needed

1. **Exact quotas by default, with `iid` as opt-in?** Recommended: yes. It enables exact counts and static checks.
2. **Dedicated DSL rather than YAML?** Recommended: yes, with JSON as the interchange form.
3. **Must a larger scale contain the smaller one** (SF 1 as a subset of SF 10)? Recommended: no. The quota tree does not provide it, and requiring it would constrain everything else.
4. **Is bit-identical output across CPU architectures a hard requirement?** Assumed yes. It costs some speed in floating-point-heavy distributions.
5. **PDGF material.** Multitude is Apache-2.0. Before closed-source code or designs reach this public repository, it must be clear who owns them and that they may be released. Until then this design uses published ideas only.
6. **Crate name.** `multitude` is already published on crates.io by someone else (as is `myriad`). Either prefix the crates (`multitude-*`, if acceptable next to the existing one) or choose another name before the first release.
