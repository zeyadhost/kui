.PHONY: test build iso run demo clean

test:
	cargo test

build:
	cd kernel && cargo build --release

iso:
	./scripts/build-iso.sh

run:
	./scripts/run.sh

demo:
	./scripts/run.sh --demo

clean:
	rm -rf build target kernel/target
