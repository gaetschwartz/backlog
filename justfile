set quiet

default:
  just --list

fmt:
  cargo fmt

test:
  cargo nextest run

release:
  cargo build --release
