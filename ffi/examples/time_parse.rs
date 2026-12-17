//! Times reading and colouring a clone's Local Changes, the work the diff waits on:
//! `cargo run --release --example time_parse -- <clone>`.

use std::{path::Path, time::Instant};

use redpen_core::local::Checkout;
use redpen_ffi::parse_patch;

fn main() {
    let folder = std::env::args().nth(1).expect("a clone's folder");
    let checkout = Checkout::open(Path::new(&folder)).expect("a clone");
    let patch = checkout.diff().expect("its diff");
    // The first run compiles each language's queries, as the first diff the app opens does; the best of the rest is
    // what each one after pays.
    let mut times = vec![];
    let mut files = vec![];
    for _ in 0..6 {
        let started = Instant::now();
        files = parse_patch(&patch);
        times.push(started.elapsed());
    }
    let first = times[0];
    let best = times[1..].iter().min().copied();
    let rows: usize = files.iter().map(|file| file.lines.len()).sum();
    let coloured = files
        .iter()
        .filter(|file| file.lines.iter().any(|line| !line.spans.is_empty()))
        .count();
    println!(
        "{} files ({coloured} coloured), {rows} rows parsed in {first:?} first, {:?} after",
        files.len(),
        best.unwrap_or_default()
    );
}
