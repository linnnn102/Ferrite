# Number of 512-byte sectors the bootloader loads for the kernel (192 KiB,
# 0x10000-0x3FFFF). Passed to nasm; must be a multiple of 64.
KERNEL_SECTORS := 384

BUILD      := build
KERNEL_ELF := kernel/target/x86_64-unknown-none/release/kernel

# User programs: separate Rust executables (user/src/bin), installed in /bin.
PROGRAMS := hello primes evil spin
USER_BIN := user/target/x86_64-unknown-none/release

.PHONY: all run debug clean kernel programs

all: $(BUILD)/os.img $(BUILD)/disk.img

# 1. Assemble the boot sector (-I tells nasm where %include files live)
$(BUILD)/boot.bin: boot/*.asm Makefile | $(BUILD)
	nasm -f bin -I boot/ boot/bootsect.asm -o $@ -DKERNEL_SECTORS=$(KERNEL_SECTORS)

# 2. Compile the Rust kernel. Must run *inside* kernel/ so Cargo finds
#    kernel/.cargo/config.toml and the linker finds linker.ld.
#    Phony, so Cargo is always asked; Cargo itself skips work if nothing changed.
kernel:
	cd kernel && cargo build --release

# 3. Strip the ELF headers: keep only the raw bytes that get loaded at 0x10000
$(BUILD)/kernel.bin: kernel | $(BUILD)
	rust-objcopy -O binary $(KERNEL_ELF) $@
	@size=$$(wc -c < $@); max=$$(( $(KERNEL_SECTORS) * 512 )); \
	if [ $$size -gt $$max ]; then \
		echo "error: kernel.bin is $$size bytes, but only $$max are loaded. Raise KERNEL_SECTORS."; \
		exit 1; \
	fi

# 4. Disk image: [boot sector][stage 2][kernel ... zero padding]
#    boot.bin already holds stage 1 + stage 2, padded to whole sectors,
#    so the kernel starts at sector (size of boot.bin / 512).
$(BUILD)/os.img: $(BUILD)/boot.bin $(BUILD)/kernel.bin
	@boot=$$(( $$(wc -c < $(BUILD)/boot.bin) / 512 )); \
	dd if=/dev/zero          of=$@ bs=512 count=$$(( boot + $(KERNEL_SECTORS) )) 2>/dev/null; \
	dd if=$(BUILD)/boot.bin   of=$@ conv=notrunc 2>/dev/null; \
	dd if=$(BUILD)/kernel.bin of=$@ bs=512 seek=$$boot conv=notrunc 2>/dev/null
	@echo "built $@"

# 5. Compile the user programs. Phony like `kernel`: Cargo skips unchanged work.
programs:
	cd user && cargo build --release

# 6. The data disk holds the file system. It is created once and never wiped,
#    so files survive rebuilds (`make clean` deletes it). Every build copies
#    the programs into its /bin and keeps all other files.
$(BUILD)/disk.img: programs tools/install.py | $(BUILD)
	@test -f $@ || { dd if=/dev/zero of=$@ bs=1M count=4 2>/dev/null; echo "created empty data disk $@"; }
	@python3 tools/install.py $@ $(addprefix $(USER_BIN)/,$(PROGRAMS))

# Boot disk = primary master (index 0), data disk = primary slave (index 1).
DRIVES = -drive format=raw,file=$(BUILD)/os.img,index=0 -drive format=raw,file=$(BUILD)/disk.img,index=1

run: $(BUILD)/os.img $(BUILD)/disk.img
	qemu-system-x86_64 $(DRIVES) -no-reboot -serial stdio -d int,cpu_reset -D $(BUILD)/qemu.log

# Starts paused and waits for a debugger on port 1234 (lldb: gdb-remote 1234)
debug: $(BUILD)/os.img $(BUILD)/disk.img
	qemu-system-x86_64 $(DRIVES) -no-reboot -serial stdio -s -S

$(BUILD):
	mkdir -p $@

clean:
	rm -rf $(BUILD)
	cd kernel && cargo clean
	cd user && cargo clean
