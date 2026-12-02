BOARDS := 482-early 482-late
BOARD ?= 482-late
ELF := thumbv4t-none-eabi/release/tekmar-482-firmware
IMAGES := target/images
RAM_ELF := target/ram/$(BOARD)
OBJCOPY ?= arm-none-eabi-objcopy

.PHONY: image ram-trial check check-ram check-485-uart $(addprefix image-,$(BOARDS)) $(addprefix check-,$(BOARDS))
image: $(addprefix image-,$(BOARDS))

$(addprefix image-,$(BOARDS)): image-%:
	RUSTC_BOOTSTRAP=1 cargo firmware --no-default-features --features $* --target-dir target/$*
	mkdir -p $(IMAGES)
	cp target/$*/$(ELF) $(IMAGES)/$*
	$(OBJCOPY) -O binary $(IMAGES)/$* $(IMAGES)/$*.bin
	python3 tools/check_image.py --board $* $(IMAGES)/$*.bin
	$(OBJCOPY) -I binary -O ihex $(IMAGES)/$*.bin $(IMAGES)/$*.hex
	$(OBJCOPY) -I ihex -O binary $(IMAGES)/$*.hex $(IMAGES)/$*.roundtrip
	cmp $(IMAGES)/$*.bin $(IMAGES)/$*.roundtrip

ram-trial:
	RUSTC_BOOTSTRAP=1 cargo firmware --no-default-features --features $(BOARD),ram-trial --target-dir target/ram-trial/$(BOARD)
	mkdir -p target/ram
	cp target/ram-trial/$(BOARD)/$(ELF) $(RAM_ELF)
	$(OBJCOPY) -O binary $(RAM_ELF) $(RAM_ELF).bin
	python3 tools/check_image.py --ram --board $(BOARD) $(RAM_ELF).bin

$(addprefix check-,$(BOARDS)): check-%: image-%
	cargo test --locked --lib --no-default-features --features $*
	RUSTC_BOOTSTRAP=1 cargo clippy --locked --release --no-default-features --features $* --target-dir target/$* --target thumbv4t-none-eabi -Zbuild-std=core -- -D warnings
	uv run --script tests/smoke.py --board $* $(IMAGES)/$*.bin
	uv run --script tests/smoke.py --board $* --fast $(IMAGES)/$*.bin

check-485-uart:
	$(MAKE) ram-trial BOARD=485-uart-trial
	RUSTC_BOOTSTRAP=1 cargo clippy --locked --release --no-default-features --features 485-uart-trial --target-dir target/ram-trial/485-uart-trial --target thumbv4t-none-eabi -Zbuild-std=core -- -D warnings
	uv run --script tests/uart485.py target/ram/485-uart-trial.bin

check: $(addprefix check-,$(BOARDS)) check-485-uart
	cargo fmt --check
	RUSTC_BOOTSTRAP=1 python3 tests/panic_guard.py
	uv run --script tests/host.py
	python3 tests/payload_test.py
	python3 tests/edit_vectors.py
	uv run --script tests/backup_test.py

check-ram: ram-trial
	uv run --script tests/smoke.py --board $(BOARD) --ram $(RAM_ELF).bin
	uv run --script tests/smoke.py --board $(BOARD) --ram --fast $(RAM_ELF).bin
