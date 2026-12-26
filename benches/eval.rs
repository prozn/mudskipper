//! Throughput of the output layer with a ready accumulator, as in search.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use mudskipper::chess::Board;
use mudskipper::eval::Accumulator;

fn eval(c: &mut Criterion) {
    let board = Board::startpos();
    let accumulator = Accumulator::new(&board);
    let side = board.side_to_move();
    let mut group = c.benchmark_group("eval");
    group.throughput(Throughput::Elements(1));
    group.bench_function("startpos", |b| {
        b.iter(|| black_box(&accumulator).evaluate(black_box(side)));
    });
    group.finish();
}

criterion_group!(benches, eval);
criterion_main!(benches);
