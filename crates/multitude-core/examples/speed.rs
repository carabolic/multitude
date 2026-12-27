//! Rough speed figures: `cargo run --release --example speed`

use std::hint::black_box;
use std::time::Instant;

use multitude_core::{Error, Key, Permutation, Quota, QuotaTree};

fn time(what: &str, n: u64, mut f: impl FnMut(u64) -> u64) {
    let start = Instant::now();
    let sum = (0..n).fold(0u64, |sum, i| sum.wrapping_add(f(i)));
    black_box(sum);
    println!(
        "{what:<44} {:>9.1} ns",
        start.elapsed().as_nanos() as f64 / n as f64
    );
}

fn main() -> Result<(), Error> {
    let key = Key::root(1);
    let rows = 1_500_000_000;
    let random = |i: u64, n: u64| key.stream(i).below(n);
    time("random value for a row", 20_000_000, |i| random(i, rows));

    let permutation = Permutation::new(key, rows)?;
    time("permutation: apply", 5_000_000, |i| permutation.apply(i));
    time("permutation: invert", 5_000_000, |i| permutation.invert(i));

    let quota = Quota::new(key, &[900_000_000, 450_000_000, 150_000_000])?;
    time("quota: category of a row", 5_000_000, |i| {
        quota.category(i) as u64
    });
    time("quota: j-th row of a category", 5_000_000, |i| {
        quota.select(2, i)
    });

    // Orders with one to seven items each, as in TPC-H at scale factor 1000.
    let classes: Vec<_> = (1..=7).map(|weight| (weight, rows / 7)).collect();
    let tree = QuotaTree::new(key, &classes)?;
    time("tree: scan, per row", 20_000_000, {
        let mut scan = tree.scan(0..20_000_000);
        move |_| scan.next().map_or(0, |e| e.offset)
    });
    time("tree: parent of a random child, no index", 2_000, |i| {
        tree.locate(random(i, tree.total())).0
    });
    for nodes in [1 << 12, 1 << 16] {
        let start = Instant::now();
        let indexed = tree.clone().with_index(nodes);
        println!(
            "tree: building index of {nodes} nodes took {:.0?}",
            start.elapsed()
        );
        time("tree: parent of a random child, indexed", 20_000, |i| {
            indexed.locate(random(i, tree.total())).0
        });
    }
    let classes: Vec<_> = (1..=7).map(|weight| (weight, 1_500_000 / 7)).collect();
    let small = QuotaTree::new(key, &classes)?.with_index(1 << 16);
    time("tree: same with 1.5 M rows, fully indexed", 50_000, |i| {
        small.locate(random(i, small.total())).0
    });
    Ok(())
}
