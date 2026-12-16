export CARGO_TARGET_DIR := $(CURDIR)/target/build
.PHONY: check app
check:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	FORWARDBOT_SKIP_TK_TESTS=1 cargo test --locked

app:
	@start=$$(date +%s); cargo build --locked --release && \
	echo "$$(hostname | shasum | cut -c1-10),$$(date -u +%FT%TZ),$$(($$(date +%s)-start))" >> timings.csv
	mkdir -p target/RatiPaint.app/Contents/{MacOS,Resources}
	cp Info.plist target/RatiPaint.app/Contents/
	cp target/build/release/ratipaint target/RatiPaint.app/Contents/MacOS/
	cp RatiPaint.icns target/RatiPaint.app/Contents/Resources/
	codesign --force --sign - target/RatiPaint.app
	codesign --verify --strict target/RatiPaint.app

.PHONY: web
web:
	CARGO_PROFILE_RELEASE_STRIP=debuginfo cargo build --release --locked --target wasm32-unknown-unknown
	wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir target/site --out-name ratipaint target/build/wasm32-unknown-unknown/release/ratipaint.wasm
	cp web/index.html target/site/
