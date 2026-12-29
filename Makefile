# Build and release of qrclip.
#
#   make build     release build for this system (target/release/qrclip)
#   make rebuild   throw away all build output, then build from scratch
#   make check     fmt, clippy and tests
#   make dist      release archives for all targets in DIST_TARGETS into dist/
#   make publish   build dist, set and push tag v$(VERSION), create the GitHub release
#                  (needs GITHUB_TOKEN; with CODEBERG_TOKEN on Codeberg too)
#   make clear     remove the debug build output (by far the largest part of target/)
#   make clean     remove all build output and dist/
#
# More platforms: add the target triple to DIST_TARGETS, e.g.
#   make dist DIST_TARGETS="x86_64-unknown-linux-musl aarch64-apple-darwin"
# Targets without a matching linker (macOS, ARM) are built by cargo-zigbuild, see ZIGBUILD_TARGETS.

NAME    := qrclip
VERSION := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n1)
TAG     := v$(VERSION)
DIST    := dist

DIST_TARGETS ?= x86_64-unknown-linux-musl x86_64-pc-windows-gnu

# zig brings its own cross linker.
ZIGBUILD_TARGETS := aarch64-unknown-linux-musl x86_64-apple-darwin aarch64-apple-darwin

.PHONY: build rebuild check dist publish clear clean $(DIST_TARGETS)

build:
	cargo build --release

rebuild:
	cargo clean
	$(MAKE) --no-print-directory build

check:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo test

dist: check
	rm -rf $(DIST)
	mkdir -p $(DIST)
	$(MAKE) --no-print-directory $(DIST_TARGETS)
	cd $(DIST) && sha256sum *.tar.gz *.zip 2>/dev/null > SHA256SUMS
	@echo "Done:" && ls -l $(DIST)

# One archive per target: qrclip-<version>-<target>.tar.gz, or .zip for Windows.
# It contains a folder, so unpacking does not scatter files in the target directory.
$(DIST_TARGETS):
	$(if $(filter $@,$(ZIGBUILD_TARGETS)),cargo zigbuild,cargo build) --release --locked --target $@
	$(eval STAGE := $(DIST)/$(NAME)-$(VERSION)-$@)
	$(eval EXE := $(if $(findstring windows,$@),$(NAME).exe,$(NAME)))
	mkdir -p $(STAGE)
	cp target/$@/release/$(EXE) README.md $(STAGE)/
	$(if $(findstring linux,$@),cp deploy/qrclip.service $(STAGE)/)
	$(if $(findstring windows,$@),\
		cd $(DIST) && zip -qr $(NAME)-$(VERSION)-$@.zip $(NAME)-$(VERSION)-$@,\
		tar -C $(DIST) -czf $(STAGE).tar.gz $(NAME)-$(VERSION)-$@)
	rm -rf $(STAGE)

publish: dist
	./deploy/publish.sh "$(TAG)" $(DIST)

# Debug output of the host and of every cross target; release builds stay.
clear:
	rm -rf target/debug target/*/debug

clean:
	rm -rf $(DIST)
	cargo clean
