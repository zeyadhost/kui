.PHONY: check test build icons iso run demo clean

check: test build check-libretro
	mkdir -p build
	cc -std=gnu11 -Wall -Wextra -Werror tests/files-ops.c -o build/test-files-ops
	./build/test-files-ops
	cc -std=gnu11 -Wall -Wextra -Werror scripts/test-monid.c -o build/test-monid
	./build/test-monid
	cc -std=gnu11 -Wall -Wextra -Werror scripts/test-desk-tools.c -o build/test-desk-tools
	./build/test-desk-tools
	cc -std=gnu11 -ffreestanding -Wall -Wextra -Werror kernel/src/monid/decode.c scripts/test-monid-lab.c -o build/test-monid-lab
	./build/test-monid-lab
	bash scripts/test-pty.sh
	python3 bridge/test_viewer.py
	python3 scripts/test_recover_home.py
	python3 scripts/test-openui3d.py
	python3 scripts/test_release_assets.py
	python3 scripts/check-repo.py --self-test
	python3 scripts/check-repo.py

.PHONY: check-libretro
check-libretro:
	mkdir -p build
	python3 scripts/pack-se98.py build/se98.rgba
	cargo build --locked -p openui-libretro
	python3 openui-libretro/host.py "$${CARGO_TARGET_DIR:-target}/debug" --check

test:
	cargo test --locked

build:
	cd kernel && cargo build --release --locked

icons:
	mkdir -p build
	python3 scripts/pack-se98.py build/se98.rgba
	python3 scripts/pack-icons.py

iso:
	./scripts/build-iso.sh

.PHONY: release-assets verify-release-assets verify-release-upload verify-published-release
release-assets verify-release-assets verify-release-upload verify-published-release: export VERSION ?= $(shell git describe --tags --exact-match HEAD 2>/dev/null)
release-assets:
	python3 scripts/release-assets.py "$$VERSION"

verify-release-assets:
	python3 scripts/release-assets.py "$$VERSION" --verify

verify-release-upload:
	python3 scripts/release-assets.py "$$VERSION" --check-upload

verify-published-release:
	python3 scripts/release-assets.py "$$VERSION" --published

.PHONY: wifi-probe check-wifi-boot lab-usb check-lab-log
wifi-probe:
	KUI_WIFI_PROBE=1 ./scripts/build-iso.sh

.PHONY: desktop-usb
desktop-usb: wifi-probe
	python3 scripts/make-lab-usb.py --desktop build/kui-8260-desktop.img

lab-usb: wifi-probe
	python3 scripts/make-lab-usb.py build/kui-lab.img

check-lab-log: wifi-probe
	python3 scripts/check-lab-log.py

.PHONY: check-boot-console
check-boot-console: wifi-probe
	python3 scripts/check-boot-console.py

check-wifi-boot: wifi-probe
	python3 scripts/check-wifi-boot.py

run:
	./scripts/run.sh

demo:
	./scripts/run.sh --demo

clean:
	rm -rf build target kernel/target

.PHONY: check-boot
check-boot: iso
	python3 scripts/check-boot.py

.PHONY: check-kernel
check-kernel:
	KUI_SELFTEST=1 ./scripts/build-iso.sh
	python3 scripts/check-kernel.py
	python3 scripts/check-block.py

.PHONY: check-wat
check-wat: iso
	python3 scripts/check-wat.py
	python3 scripts/check-gateway.py --wat

.PHONY: check-shell
check-shell: iso
	python3 scripts/check-shell.py
	python3 scripts/check-terminal.py

.PHONY: check-python
check-python: iso
	python3 scripts/check-python.py

.PHONY: check-doom
check-doom: iso
	python3 scripts/check-doom.py

.PHONY: check-ssh
check-ssh: iso
	python3 scripts/check-ssh.py

.PHONY: check-unix
check-unix: iso
	python3 scripts/check-unix.py

.PHONY: check-emacs
check-emacs: iso
	python3 scripts/check-emacs.py

.PHONY: check-hardware
check-hardware: iso
	python3 scripts/check-hardware.py
	python3 scripts/check-display.py

.PHONY: check-dns
check-dns: iso
	KUI_NIC=virtio python3 scripts/check-dns.py
	KUI_NIC=e1000 python3 scripts/check-dns.py
	KUI_NIC=rtl8139 python3 scripts/check-dns.py

.PHONY: check-clock
check-clock: iso
	python3 scripts/check-clock.py

.PHONY: check-print check-print-ippeve
check-print: iso
	python3 scripts/check-print.py

check-print-ippeve: iso
	cargo build --locked -p openui-core --example openui-paper
	python3 scripts/check-print-ippeve.py

.PHONY: check-gateway check-gateway-live
check-gateway: iso
	cc -no-pie -Ibuild/tools/bearssl-0.6/inc scripts/test-gateway.c build/tools/bearssl-0.6/build/libbearssl.a -o build/test-gateway
	./build/test-gateway
	python3 scripts/check-gateway.py

check-gateway-live: iso
	python3 scripts/check-gateway.py --live

.PHONY: monid-smoke check-monid
monid-smoke:
	python3 scripts/monid-smoke.py

.PHONY: check-monid-tools
check-monid-tools: iso
	python3 scripts/check-https.py --monid-tools

check-monid: iso
	python3 scripts/check-https.py --reddit
	python3 scripts/check-https.py --monid

.PHONY: check-provider-keys
check-provider-keys: iso
	python3 scripts/check-provider-keys.py
	python3 scripts/check-https.py --provider-keys
	python3 scripts/check-gateway.py --provider-keys

.PHONY: check-https check-hotplug
check-https: iso
	cc scripts/test-esp-at.c -o build/test-esp-at
	./build/test-esp-at
	python3 scripts/check-https.py
check-hotplug: iso
	python3 scripts/check-hotplug.py

.PHONY: check-install
check-install: iso
	python3 scripts/check-install.py

.PHONY: check-home
check-home: iso
	python3 scripts/check-home.py
	python3 scripts/check-nvme-home.py

.PHONY: check-fat
check-fat: iso
	python3 scripts/check-fat.py

.PHONY: check-paint
check-paint: iso
	python3 scripts/check-paint.py
	python3 scripts/check-files.py

.PHONY: check-package
check-package: iso
	python3 scripts/check-package.py

.PHONY: check-gpu
check-gpu: iso
	python3 scripts/check-gpu.py

.PHONY: check-openui-3d
check-openui-3d: iso
	python3 scripts/check-openui-3d.py

.PHONY: check-power
check-power: iso
	python3 scripts/check-power.py

.PHONY: check-examples
check-examples: iso
	python3 scripts/check-examples.py

.PHONY: check-desktop
check-desktop: iso check-clock
	python3 scripts/check-compact-assets.py
	python3 scripts/check-start.py
	python3 scripts/check-openui-messages.py
	python3 scripts/check-generated.py
	python3 scripts/check-mutation-review.py
	python3 scripts/check-pulse.py
	python3 scripts/check-files.py
	python3 scripts/check-viewers.py

.PHONY: check-x11 check-emacs-gui
check-x11: iso
	python3 scripts/check-x11.py

check-emacs-gui: iso
	python3 scripts/check-emacs-gui.py

.PHONY: xenon xenon-package check-xenon check-xenon-all
xenon:
	./scripts/build-xenon.sh

xenon-package: xenon
	python3 scripts/package-xenon.py

check-xenon: xenon
	python3 scripts/check-xenon.py --mode qemu

check-xenon-all: xenon
	python3 scripts/check-xenon.py --mode all

# Run on the build host. The local Xenon/XeLL lab is not needed for CI.
.PHONY: all-targets check-all check-xenon-usb
all-targets: iso xenon-package

# Serialize ISO builders and QEMU tests even when invoked with -j.
.NOTPARALLEL: check-all
check-all: check check-desktop check-fat check-kernel check-xenon check-xenon-usb xenon-package

check-xenon-usb:
	cargo test --locked -p openui-core --test xenon_ehci -- --ignored --test-threads=1
