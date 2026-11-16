set quiet

default:
  just --list

fmt:
  cargo fmt

test:
  cargo nextest run

bench:
  cargo bench --bench commands

release:
  cargo build --release
