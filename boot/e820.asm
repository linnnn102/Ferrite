; Asks the BIOS for the physical memory map (int 0x15, eax=0xE820) and stores
; it at MEMORY_MAP for the kernel: a u32 entry count at +0, then 24-byte entries
; from +8 (base u64, length u64, type u32, ACPI attributes u32).
MEMORY_MAP     equ 0x5000
MAX_E820       equ 64

[bits 16]
detect_memory:
    pusha
    xor ax, ax
    mov es, ax
    mov di, MEMORY_MAP + 8  ; ES:DI = where the BIOS writes the next entry
    xor ebx, ebx            ; continuation value: 0 = first entry
    xor bp, bp              ; entries stored so far
.next:
    mov eax, 0xE820
    mov edx, 0x534D4150     ; 'SMAP', a magic value the BIOS checks
    mov ecx, 24             ; size of our entry buffer
    mov dword [es:di + 20], 1 ; default attributes: "valid", if the BIOS writes only 20 bytes
    int 0x15
    jc .done                ; carry: no more entries (or not supported)
    cmp eax, 0x534D4150     ; the BIOS echoes 'SMAP' on success
    jne .done
    test ecx, ecx           ; skip empty answers
    jz .skip
    inc bp
    add di, 24
.skip:
    test ebx, ebx           ; ebx = 0 after the last entry
    jz .done
    cmp bp, MAX_E820
    jb .next
.done:
    movzx eax, bp
    mov [MEMORY_MAP], eax
    popa
    ret
