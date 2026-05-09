.PHONY: help build run clean setup install-deps

APP_NAME = vrc-gpt-realtime-translate
TARGET   = x86_64-pc-windows-gnu

help:
	@echo "Targets:"
	@echo "  install-deps  - Install mingw-w64 toolchain"
	@echo "  setup         - Install Windows cross-compilation target"
	@echo "  build         - Build release .exe for Windows"
	@echo "  run           - build + run the .exe"
	@echo "  clean         - Clean build artifacts"

install-deps:
	sudo apt update
	sudo apt install -y mingw-w64

setup:
	rustup target add $(TARGET)

build: setup
	cargo build --release --target $(TARGET)
	@echo ""
	@echo "exe: target/$(TARGET)/release/$(APP_NAME).exe"

run: build
	./target/$(TARGET)/release/$(APP_NAME).exe

clean:
	cargo clean
