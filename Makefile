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

AI_FILES := web/ai.mjs web/recovery.mjs web/cache.mjs web/generate.mjs web/stages.mjs web/local.mjs web/router.mjs

.PHONY: web
web:
	CARGO_PROFILE_RELEASE_STRIP=debuginfo cargo build --release --locked --target wasm32-unknown-unknown
	wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir target/bindings --out-name ratipaint target/build/wasm32-unknown-unknown/release/ratipaint.wasm
	@set -e; \
	revision=$$(cat target/bindings/ratipaint.js target/bindings/ratipaint_bg.wasm $(AI_FILES) | shasum -a 256 | cut -c1-16); \
	mkdir -p "target/site/$$revision"; \
	cp target/bindings/ratipaint.js target/bindings/ratipaint_bg.wasm $(AI_FILES) "target/site/$$revision/"; \
	sed "s|\./build/|./$$revision/|" web/index.html > target/site/index.html
