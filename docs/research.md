# Research: prior work and what to take from it

Status: December 2026. Companion to [design.md](design.md).

How each source was read is marked: **[code]** source read, **[paper]** paper opened and the relevant parts read,
**[abstract]** only an abstract, summary or README seen. Treat the last group as pointers to follow up.

## 1. Our own lineage

| Work | What it is | Christoph an author? |
|---|---|---|
| Myriad, [PVLDB 5(12) 2012](https://www.vldb.org/pvldb/vol5/p1890_alexanderalexandrov_vldb2012.pdf) [paper], [code](https://github.com/TU-Berlin-DIMA/myriad-toolkit) [code] | C++ generator toolkit, XML spec compiled to C++ | no (Alexandrov, Tzoumas, Markl) |
| [Oligos](https://github.com/TU-Berlin-DIMA/oligos) [code] | Profiles DB2/Oracle catalogs, emits Myriad specs | yes (with Marie Hoffmann) |
| [Issues in Big Data Testing and Benchmarking](https://dblp.org/pid/131/5951.html), DBTest 2013 [abstract] | Realistic, privacy-aware, scalable data from real data | yes |
| Challenges and Opportunities in Big Data Generation, Informatiktage 2014 [abstract] | same theme | yes |
| ADABench, TPCTC 2019 [abstract] | ML benchmark, precursor of TPCx-AI | yes |
| TPCx-AI, [PVLDB 16(12) 2023](https://www.vldb.org/pvldb/vol16/p3649-rabl.pdf) [paper] | PDGF extended to images and audio | yes |
| PDGF: [TPC-H implementation](https://www.tpc.org/tpctc/tpctc2011/slides_and_papers/A_PDGF_Implementation_for_TPC_H.pdf), [updates](https://research.spec.org/icpe_proceedings/2012/p169.pdf), [meta generators](https://dbtest2013.soe.ucsc.edu/papers/a5-Rabl.pdf), [DBSynth, SIGMOD 2015](https://doi.org/10.1145/2723372.2735378) [abstract] | Java, XML-configured, hierarchical seeding | no |
| [regxlar](https://github.com/carabolic/regxlar) [code] | Random strings from a regex via an automaton | written by Umar Maqsud |

### The idea worth keeping

Myriad and PDGF share one insight: **if any record can be recomputed from its position, nodes never need
to talk to each other.** A foreign key is an index, and the referenced record is regenerated locally.
They differ in granularity: PDGF seeds per column, Myriad gives each record one fixed-length chunk of the
random stream because skipping was expensive. Counter-based random functions make skipping free, so we can
have PDGF's per-cell independence without its cost.

### What the old code teaches

Found by reading the code at current HEAD. Each one motivates a design rule.

| Finding | Where | Rule for Multitude |
|---|---|---|
| `O.totalPrice = sum(L.price)` is constraint 6 in the 2012 paper, but the aggregate provider is a stub: `return 0.43;` | `AggregateChildFieldValueProvider.h:46` | Aggregates are part of the core, not an add-on |
| Children live in fixed slots of `max_children`; unused slots are "invalid records" skipped via exceptions. Child IDs have holes and row counts are unknown before the run | `ClusteredReferenceProvider.h` | Dense child IDs, exact counts known at compile time |
| Substreams are handed out in initialisation order, so adding a table changes the data of later tables | `RandomSequenceGenerator.h`, `initialize()` | Key randomness by stable name, never by order |
| Streams are additive offsets: 2^48 per table, 256 per record. More than 256 draws runs into the next record; more than 2^40 records runs into the next table | `RNG.cpp`, `HashRandomStream` offsets | Hash structured keys; no shared linear stream |
| Bucket sampling subtracts the wrong cumulative probability. An isolated copy of the logic, wanting 0.2/0.3/0.5 over three buckets, returned 0.47/0.48/0.05. It also casts a negative float to unsigned, which is undefined behaviour in C++ | `CombinedPrFunction.h:657` | Statistical conformance tests for every primitive |
| Oligos reads per-column statistics only; there is no joint profiling | whole code base | Profile dependencies, not just columns |
| regxlar stops only when a state has no outgoing transitions. `[a-z]{2,4}` therefore always yields 4 characters and `[a-z]+` always runs to the 4000 limit | `Regxlar.java`, `generateNext` | Choose length and weighting explicitly (design §6) |

PDGF's configuration was easier because it needed no compile step and had one concept per column. TPCx-AI adds
two practical lessons. The scale factor was mapped to on-disk size by a *solver* over per-table scaling
functions, so size estimation is a real user need. And train, serving and scoring sets came from the same
model with different seeds.

## 2. Related work by problem

### Coordination-free generation
- **Counter-based RNGs** ([Salmon et al., SC'11](https://users.cs.utah.edu/~hari/teaching/bigdata/random123sc11.pdf)) [abstract]:
  Philox and Threefry; the n-th number is a pure function of key and counter.
- **KaGen** ([Funke et al.](https://arxiv.org/pdf/1710.07565)) [paper]: communication-free graph generation.
  Workers recursively split a universe and draw *hypergeometric* variates seeded by the recursion node, so
  all of them agree on every split without a message. **This is the most useful transfer found here**; it is the basis of design §3.
- **Small-domain permutations** ([swap-or-not](https://arxiv.org/pdf/1208.1176)) [abstract], Feistel with cycle walking:
  a stateless shuffle of `0..n` with an inverse. Gives unique keys in random order.

### Constraints on counts and aggregates
- **QAGen, MyBenchmark, DataSynth, [Touchstone](https://www.usenix.org/node/216018), [Mirage](https://pure.ecnu.edu.cn/en/publications/mirage-generating-enormous-databases-for-complex-workloads/)** [abstract]: databases that meet given query cardinalities.
- **Hydra / [PiGen](https://www.vldb.org/pvldb/vol15/p998-sanghi.pdf)** [paper]: express cardinality constraints as a linear program over *regions*, solve once into a
  small summary, then generate rows on demand from it. The pattern to copy: **solve at compile time, expand at run time.**
- **[Linked data under cardinality and integrity constraints](https://arxiv.org/pdf/2103.14435)** [paper]: assigning foreign keys under such constraints is
  NP-hard. A complete checker for arbitrary constraints is therefore not a realistic goal.
- **[Fixed-sum vectors](https://arxiv.org/pdf/2501.16936)** [abstract]: sampling values with a prescribed sum; notes that the popular DRS method is not always uniform.

### Multivariate structure
- **Copulas** ([overview](https://blogs.sas.com/content/iml/2021/07/05/introduction-copulas.html)): separate marginals from dependence, and work row by row. Iman-Conover needs the whole
  column in memory, so it does not fit.
- **[PrivBench](https://www.vldb.org/pvldb/vol18/p413-zheng.pdf)** [abstract]: sum-product networks plus foreign-key fan-out under differential privacy. Relevant to the profiler.
- **[SDV](https://arxiv.org/html/2506.17847v1)** [abstract]: the best-known learned multi-table synthesiser; source-available licence.

### Languages and algebra
- **DGL** ([Bruno and Chaudhuri, VLDB 2005](https://www.microsoft.com/en-us/research/publication/flexible-database-generators/)) [abstract]: functional, iterator-based generation language, attachable to `CREATE TABLE`.
- **[Parsing Randomness](https://arxiv.org/pdf/2203.00652)** [paper]: "free generators" are data that can be read as a sampler *or* as something else. This
  is what makes one definition serve generation, analysis and explanation.
- **[Selective functors](https://hackage.haskell.org/package/selective)** [abstract]: between applicative and monad; branches are all visible statically, one is chosen at run time.
- **[QuickCheck's `Gen` is only "morally" a monad](https://hackage.haskell.org/package/QuickCheck-2.17.0.0/src/src/Test/QuickCheck/Gen.hs)**: the laws hold for the distribution, not for the concrete value at a seed. Matters for design §4.
- **[MacIver on regular languages](https://drmaciver.com/2017/03/fully-automated-luxury-boltzmann-sampling-for-regular-languages/)** [abstract]: weighted, length-controlled sampling from a DFA.
- **CUE, KCL, Pkl, Nickel**: typed configuration languages. Good models for error messages; none knows about distributions or cardinality.

### Current open-source generators
| Tool | Strength | Gap for us |
|---|---|---|
| [tpcgen-rs](https://github.com/datafusion-contrib/tpcgen-rs) (formerly tpchgen-rs) | Rust, Arrow/Parquet; [SF100 Parquet in about 1:14](https://docs.rs/crate/tpchgen/1.1.0/source/README.md) by its own numbers | Fixed schemas |
| [synth](https://github.com/shuttle-hq/synth) | Rust, declarative | Targets millions of rows; development has slowed |
| [dbldatagen](https://github.com/databrickslabs/dbldatagen) | Repeatable, runs at billions of rows | Needs Spark; spec is Python code |

**The gap.** Tools found are either fast with fixed schemas, declarative but small-scale, or constraint-exact but
research prototypes. None of those reviewed combines a checked declarative language, coordination-free
scale and exact aggregates. This was a survey, not an exhaustive search.

## 3. Not covered

- The 2011 Myriad paper (its TU Berlin host is retired) and the PDGF, ADABench and DBTest full texts were not read.
- The closed-source PDGF text and image work, which is still to come.
- A search surfaced US patents on synthetic test data (for example US 9710365 and US 10467130). They have not been assessed.
