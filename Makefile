TARGET  := aarch64-unknown-none
OUT     := out
OBJCOPY ?= llvm-objcopy
PORT    ?= /dev/ttyUSB0
IMG     ?= $(OUT)/hello-kernel8.img

.PHONY: all chainboot hello send clean qemu qemu-pty run sdcard

all: chainboot hello send

$(OUT):
	@mkdir -p $(OUT)

chainboot: | $(OUT)
	cargo build -p chainboot --target $(TARGET) --release
	$(OBJCOPY) -O binary target/$(TARGET)/release/chainboot $(OUT)/chainboot-kernel8.img
	@echo "  -> $(OUT)/chainboot-kernel8.img  ($$(stat -c%s $(OUT)/chainboot-kernel8.img) bytes)"

hello: | $(OUT)
	cargo build -p hello --target $(TARGET) --release
	$(OBJCOPY) -O binary target/$(TARGET)/release/hello $(OUT)/hello-kernel8.img
	@echo "  -> $(OUT)/hello-kernel8.img ($$(stat -c%s $(OUT)/hello-kernel8.img) bytes)"

send:
	cargo build -p chainboot-send --release

# Interactive QEMU run (Ctrl-A X to quit).
qemu: chainboot
	qemu-system-aarch64 -M raspi3b -kernel $(OUT)/chainboot-kernel8.img \
		-serial mon:stdio -display none

# QEMU with the PL011 on a pty, for driving with chainboot-send.
qemu-pty: chainboot
	qemu-system-aarch64 -M raspi3b -kernel $(OUT)/chainboot-kernel8.img \
		-serial pty -display none

# Build the test kernel and push it to a real board.
run: hello send
	./target/release/chainboot-send --port $(PORT) --wait $(IMG)

# Files to copy onto the SD card (firmware blobs not included).
sdcard: chainboot
	@mkdir -p $(OUT)/boot
	cp $(OUT)/chainboot-kernel8.img $(OUT)/boot/kernel8.img
	cp boot/config.txt $(OUT)/boot/config.txt
	@echo "  -> $(OUT)/boot/  (add bootcode.bin / start*.elf / fixup*.dat / *.dtb from the firmware repo)"

clean:
	cargo clean
	rm -rf $(OUT)
