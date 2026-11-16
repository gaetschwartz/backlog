mod fixture;

use std::cell::Cell;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use criterion::measurement::WallTime;
use criterion::{
    BenchmarkGroup, BenchmarkId, Criterion, SamplingMode, criterion_group, criterion_main,
};
use fixture::{Fixtures, Remotes, Sandbox};

const EMPTY: usize = 0;
const SMALL: usize = 100;
const BIG: usize = 1_000;
const SIZES: [usize; 3] = [EMPTY, SMALL, BIG];
const REMOVABLE_SIZES: [usize; 2] = [SMALL, BIG];
const REMOVE_MANY: usize = 100;
const SAMPLES: usize = 10;
const WARM_UP: Duration = Duration::from_millis(300);
const FAST_MEASUREMENT: Duration = Duration::from_secs(3);
const SLOW_MEASUREMENT: Duration = Duration::from_secs(1);
const SLOW_THRESHOLD: usize = 1_000;
const CREATED_LOCATION: &str = "src/mod_05.rs:10-30";

#[derive(Clone, Copy)]
struct Scenario {
    name: &'static str,
    remotes: Remotes,
    args: &'static [&'static str],
}

const CHECKS: [Scenario; 3] = [
    Scenario {
        name: "no_remotes",
        remotes: Remotes::Absent,
        args: &["check"],
    },
    Scenario {
        name: "remotes",
        remotes: Remotes::Present,
        args: &["check"],
    },
    Scenario {
        name: "staged_remotes",
        remotes: Remotes::Present,
        args: &["check", "--staged"],
    },
];

const LISTS: [Scenario; 3] = [
    Scenario {
        name: "human",
        remotes: Remotes::Present,
        args: &["list"],
    },
    Scenario {
        name: "raw",
        remotes: Remotes::Present,
        args: &["list", "-r"],
    },
    Scenario {
        name: "all",
        remotes: Remotes::Present,
        args: &["list", "--all"],
    },
];

fn slow_enabled() -> bool {
    std::env::var_os("BACKLOG_BENCH_SLOW").is_some_and(|value| value == "1")
}

fn tune(group: &mut BenchmarkGroup<'_, WallTime>, size: usize) {
    group.sample_size(SAMPLES).warm_up_time(WARM_UP);
    if size >= SLOW_THRESHOLD {
        group
            .sampling_mode(SamplingMode::Flat)
            .measurement_time(SLOW_MEASUREMENT);
    } else {
        group
            .sampling_mode(SamplingMode::Auto)
            .measurement_time(FAST_MEASUREMENT);
    }
}

fn repeat(sandbox: &Sandbox, dir: &Path, args: &[&str], iterations: u64) -> Duration {
    let mut total = Duration::ZERO;
    for _ in 0..iterations {
        let command = sandbox.backlog_command(dir, args);
        total += sandbox.timed(command, args).0;
    }
    total
}

fn read_only(c: &mut Criterion, fixtures: &Fixtures, group_name: &str, scenarios: &[Scenario]) {
    let mut group = c.benchmark_group(group_name);
    for size in SIZES {
        tune(&mut group, size);
        for scenario in scenarios {
            group.bench_with_input(BenchmarkId::new(scenario.name, size), &size, |b, &size| {
                let workspace = fixtures.shared(size);
                workspace.set_remotes(&fixtures.sandbox, scenario.remotes);
                b.iter_custom(|iterations| {
                    repeat(
                        &fixtures.sandbox,
                        workspace.path(),
                        scenario.args,
                        iterations,
                    )
                });
            });
        }
    }
    group.finish();
}

fn check(c: &mut Criterion, fixtures: &Fixtures) {
    read_only(c, fixtures, "check", &CHECKS);
}

fn list(c: &mut Criterion, fixtures: &Fixtures) {
    read_only(c, fixtures, "list", &LISTS);
}

fn create(c: &mut Criterion, fixtures: &Fixtures) {
    let counter = Cell::new(0_u64);
    let mut group = c.benchmark_group("create");
    for size in SIZES {
        tune(&mut group, size);
        group.bench_with_input(BenchmarkId::new("one", size), &size, |b, &size| {
            let workspace = fixtures.shared(size);
            workspace.set_remotes(&fixtures.sandbox, Remotes::Present);
            b.iter_custom(|iterations| {
                let mut total = Duration::ZERO;
                for _ in 0..iterations {
                    counter.set(counter.get() + 1);
                    let note = format!(
                        "Benchmark entry {} created against {size} existing entries to time a single create.",
                        counter.get()
                    );
                    let args = [
                        "create",
                        "--priority",
                        "3",
                        "--tags",
                        "core",
                        "--",
                        &note,
                        CREATED_LOCATION,
                    ];
                    let mut command = fixtures.sandbox.backlog_command(workspace.path(), &args);
                    command.stdout(Stdio::piped());
                    let (elapsed, output) = fixtures.sandbox.timed(command, &args[..1]);
                    total += elapsed;
                    let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                    workspace.forget_created(&fixtures.sandbox, &id);
                }
                workspace.assert_entry_files(size);
                total
            });
        });
    }
    group.finish();
}

fn remove(c: &mut Criterion, fixtures: &Fixtures) {
    let mut group = c.benchmark_group("rm");
    for size in REMOVABLE_SIZES {
        tune(&mut group, size);
        group.bench_with_input(BenchmarkId::new("one", size), &size, |b, &size| {
            let workspace = fixtures.shared(size);
            let next = Cell::new(0_usize);
            b.iter_custom(|iterations| {
                let mut total = Duration::ZERO;
                for _ in 0..iterations {
                    let id = &workspace.ids[next.get() % workspace.ids.len()];
                    next.set(next.get() + 1);
                    let text = std::fs::read(workspace.entry_file(id))
                        .unwrap_or_else(|error| panic!("read entry {id}: {error}"));
                    let args = ["rm", id.as_str()];
                    let command = fixtures.sandbox.backlog_command(workspace.path(), &args);
                    total += fixtures.sandbox.timed(command, &args).0;
                    workspace.restore(&fixtures.sandbox, id, &text);
                }
                workspace.assert_entry_files(size);
                total
            });
        });
    }
    for size in REMOVABLE_SIZES {
        tune(&mut group, size);
        group.bench_with_input(BenchmarkId::new("many", size), &size, |b, &size| {
            remove_ids(b, fixtures, size, size.min(REMOVE_MANY));
        });
    }
    if slow_enabled() {
        tune(&mut group, BIG);
        group.bench_with_input(BenchmarkId::new("all", BIG), &BIG, |b, &size| {
            remove_ids(b, fixtures, size, size);
        });
    }
    group.finish();
}

fn remove_ids(
    b: &mut criterion::Bencher<'_, WallTime>,
    fixtures: &Fixtures,
    size: usize,
    count: usize,
) {
    b.iter_custom(|iterations| {
        let mut total = Duration::ZERO;
        for _ in 0..iterations {
            let workspace = fixtures.extract(size);
            let mut args: Vec<&str> = vec!["rm"];
            args.extend(workspace.ids.iter().take(count).map(String::as_str));
            let command = fixtures.sandbox.backlog_command(workspace.path(), &args);
            total += fixtures.sandbox.timed(command, &args[..1]).0;
            workspace.assert_entry_files(size - count);
        }
        total
    });
}

fn everything(c: &mut Criterion) {
    let fixtures = Fixtures::new();
    check(c, &fixtures);
    list(c, &fixtures);
    create(c, &fixtures);
    remove(c, &fixtures);
}

criterion_group!(benches, everything);
criterion_main!(benches);
