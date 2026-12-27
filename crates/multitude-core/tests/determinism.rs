//! The contract: output depends on key and position only, never on how the work is divided,
//! and never on the platform.

use multitude_core::{Key, Permutation, Quota, QuotaTree, SEMANTICS_VERSION, math};

/// Order-independent digest: rows are hashed on their own and added up.
fn digest(key: Key, rows: impl Iterator<Item = [u64; 3]>) -> u64 {
    rows.fold(0, |sum, row| {
        let name = format!("{row:?}");
        sum.wrapping_add(key.child(&name).to_bits())
    })
}

/// A two-table dataset: orders with a region, and items with a unique key and a price.
fn generate(workers: u64) -> (u64, u64) {
    let seed = Key::root(2026);
    let orders = 30_000;
    let region = Quota::new(seed.child("order.region"), &[18_000, 9_000, 3_000]).unwrap();
    let items = QuotaTree::new(
        seed.child("order.items"),
        &[(0, 3_000), (1, 15_000), (4, 12_000)],
    )
    .unwrap();
    let item_key = Permutation::new(seed.child("item.id"), items.total()).unwrap();
    let price = seed.child("item.price");
    assert_eq!(items.rows(), orders);
    let hash = Key::root(0);

    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|worker| {
                let (region, items, item_key) = (&region, &items, &item_key);
                scope.spawn(move || {
                    // Orders and items are partitioned independently of each other.
                    let part = |n: u64| n * worker / workers..n * (worker + 1) / workers;
                    let order_rows = part(orders)
                        .map(|row| [row, region.category(row) as u64, items.entry(row).weight]);
                    let item_rows = part(items.total()).map(|item| {
                        let (order, _) = items.locate(item);
                        let amount = -math::ln(price.stream(item).unit()) * 100.0;
                        [item_key.apply(item), order, amount.to_bits()]
                    });
                    (digest(hash, order_rows), digest(hash, item_rows))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .fold((0, 0), |a, b| {
                (u64::wrapping_add(a.0, b.0), u64::wrapping_add(a.1, b.1))
            })
    })
}

#[test]
fn identical_for_any_number_of_workers() {
    let expected = generate(1);
    for workers in [2, 3, 8] {
        assert_eq!(generate(workers), expected, "{workers} workers");
    }
}

/// If this fails, generated data has changed for every user. Either undo the change, or
/// increase `SEMANTICS_VERSION` and record the new values.
#[test]
fn golden_values() {
    assert_eq!(SEMANTICS_VERSION, 1);
    let key = Key::root(42).child("golden");
    let mut stream = key.stream(7);
    let large = Permutation::new(key, 1_000_000_007).unwrap();
    // Billions of rows: exercises every sampling method down the tree.
    let tree = QuotaTree::new(key, &[(1, 5_000_000_000), (2, 70_000), (7, 3_000_000_000)]).unwrap();
    let located = tree.locate(12_345_678_901);
    let actual = [
        key.to_bits(),
        stream.next_u64(),
        stream.unit().to_bits(),
        math::ln(12.75).to_bits(),
        math::exp(-3.3).to_bits(),
        large.apply(123_456_789),
        located.0,
        located.1,
        generate(1).0,
        generate(1).1,
    ];
    let expected = [
        0x43586c91a11d387a,
        0x375988ac9b9f23c0,
        0x3fe8e606c524d5c5,
        0x40045d3f7fd3e408,
        0x3fa2e259bb85be84,
        0x70a7720,
        0xe26adcc6,
        0x2,
        0x823e3966cfe1f2aa,
        0xae1745d83413d366,
    ];
    assert_eq!(actual, expected, "{actual:#x?}");
}
