WASM := target/wasm32-unknown-unknown/release/focusscore_ffi.wasm

.PHONY: check wasm
## What CI runs: format, lints, every test, then the WebAssembly module and
## the browser side's tests against it.
check: wasm
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace --all-targets
	cargo test --workspace --doc
	cd js && node --test test/*.test.mjs

## The module the AudioWorklet plays, copied next to the JavaScript.
wasm:
	cargo build -p focusscore-ffi --release --target wasm32-unknown-unknown
	mkdir -p js/dist
	cp $(WASM) js/dist/focusscore.wasm
