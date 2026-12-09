# Build und Release von qrclip.
#
#   make build     Release-Build fuer das eigene System (target/release/qrclip)
#   make check     fmt, clippy und Tests
#   make dist      Release-Archive fuer alle Ziele in DIST_TARGETS nach dist/
#   make publish   dist bauen, Tag v$(VERSION) setzen und pushen, Release auf Codeberg anlegen
#
# Weitere Plattformen: Ziel-Triple in DIST_TARGETS ergaenzen, z. B.
#   make dist DIST_TARGETS="x86_64-unknown-linux-musl aarch64-apple-darwin"
# Ziele ohne passenden Linker (macOS, ARM) baut cargo-zigbuild, siehe ZIGBUILD_TARGETS.

NAME    := qrclip
VERSION := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n1)
TAG     := v$(VERSION)
DIST    := dist

DIST_TARGETS ?= x86_64-unknown-linux-musl x86_64-pc-windows-gnu

# Diese Ziele laufen ueber cargo-zigbuild, weil zig den Cross-Linker mitbringt.
ZIGBUILD_TARGETS := aarch64-unknown-linux-musl x86_64-apple-darwin aarch64-apple-darwin

.PHONY: build check dist publish clean $(DIST_TARGETS)

build:
	cargo build --release

check:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo test

dist: check
	rm -rf $(DIST)
	mkdir -p $(DIST)
	$(MAKE) --no-print-directory $(DIST_TARGETS)
	cd $(DIST) && sha256sum *.tar.gz *.zip 2>/dev/null > SHA256SUMS
	@echo "Fertig:" && ls -l $(DIST)

# Ein Archiv pro Ziel: qrclip-<version>-<target>.tar.gz bzw. .zip fuer Windows.
# Das Archiv enthaelt einen Ordner, damit Entpacken nichts im Zielverzeichnis verstreut.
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

clean:
	rm -rf $(DIST)
	cargo clean
