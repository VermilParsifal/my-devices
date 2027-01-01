"""Offline Skyfall v104 playback check. No HID access or firmware output."""
import hashlib
import math
import struct
import sys
from pathlib import Path

from unicorn import Uc, UC_ARCH_ARM, UC_MODE_THUMB, UC_MODE_MCLASS, UC_HOOK_CODE
from unicorn.arm_const import UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_SP

image = Path(sys.argv[1]).read_bytes()
if hashlib.sha256(image).hexdigest() != "f63aab9506498ac1cdc218e2973ad13db3647c695bc7ee1d200a0bf5dbf892f8":
    raise ValueError("Expected factory HTK3100UA v104")
base = 0x1010210
stop = 0x1010000
cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
cpu.mem_map(stop, 0x30000)
cpu.mem_write(base, image[16:])
cpu.mem_map(0x20000, 0x50000)
cpu.mem_write(0x21a90, bytes([25]))
cpu.mem_write(0x20efa, bytes([25]))
cpu.mem_write(0x21b70, bytes([1]))  # independent side strips

def invoke(offset):
    cpu.reg_write(UC_ARM_REG_SP, 0x6ff00)
    cpu.reg_write(UC_ARM_REG_LR, stop | 1)
    cpu.emu_start((base + offset) | 1, stop, count=500000)
    assert cpu.reg_read(UC_ARM_REG_PC) == stop

# Simulate the flash-read routine with synthetic frames, never a real device.
palette = [(30, 204, 240), (200, 50, 255), (255, 155, 12)]
steps = 32
colors = [bytes(round(c * math.sin(math.pi * i / steps)**2 * 0.5) for c in color)
          for color in palette for i in range(steps)]
# Feed the stock decoder in virtual RAM. Stop before any flash driver runs.
records = []
for index, rgb in enumerate(colors):
    for part in range(7):
        virtual = bytearray(66)
        virtual[3:9] = struct.pack("<BBBBH", index, part, 1, len(colors), 15)
        virtual[10:] = (rgb * 126)[56 * part:56 * (part + 1)].ljust(56, bytes(1))
        cpu.mem_write(0x2163c, bytes(virtual))
        invoke(0x2f80)
    assert cpu.mem_read(0x20158, 1)[0] == 128
    record = bytes(cpu.mem_read(0x2167e, 382))
    assert record[:378] == rgb * 126
    assert record[378:381] == struct.pack("<HB", 15, len(colors))
    records.append(record)
    cpu.mem_write(0x20158, bytes(1))

# Start with clean animation state. Only the records survive.
cpu.mem_write(0x2163c, bytes(64 + 2 + 512))
reads = []
def read_frame(uc, addr, size, data):
    src, dst, length = [uc.reg_read(r) for r in (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2)]
    frame, rest = divmod(src - 0x1059000, 512)
    assert 0 <= frame < len(colors) and rest == 0 and length == 382 and dst == 0x20b48
    reads.append(frame)
    uc.mem_write(dst, records[frame])
    uc.reg_write(UC_ARM_REG_PC, uc.reg_read(UC_ARM_REG_LR))

cpu.hook_add(UC_HOOK_CODE, read_frame, begin=base + 0x16468, end=base + 0x16468)
invoke(0xa8d4)
assert reads == [0]
reads.clear()
for tick in range(2 * len(colors) * 3):
    invoke(0xa7e8)
    expect = (tick // 3) % len(colors)
    assert reads[-1] == expect
    for row, col in ((0, 0), (2, 12), (5, 17)):
        assert cpu.mem_read(0x20f03 + row * 104 + col * 4, 3) == colors[expect]
assert reads == list(range(len(colors))) * 2
print("PASS: two 96-frame loops, 576 ticks, three key positions, no host LED stream")
