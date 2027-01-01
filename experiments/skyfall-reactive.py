"""Offline only. Runs a separate Thumb module and factory reference code in Unicorn."""
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

from unicorn import Uc, UC_ARCH_ARM, UC_MODE_THUMB, UC_MODE_MCLASS, UC_HOOK_BLOCK, UC_HOOK_CODE
from unicorn.arm_const import UC_ARM_REG_R0, UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_SP

if not __debug__:
    raise RuntimeError("Assertions are required for this test")
factory = Path(sys.argv[1]).read_bytes()
if hashlib.sha256(factory).hexdigest() != "f63aab9506498ac1cdc218e2973ad13db3647c695bc7ee1d200a0bf5dbf892f8":
    raise ValueError("Expected HTK3100UA v104")
llvm = Path(os.environ.get("LLVM_BIN", "C:/Program Files/LLVM/bin"))
with tempfile.TemporaryDirectory() as tmp:
    elf = Path(tmp) / "model.elf"
    raw = Path(tmp) / "model.text"
    subprocess.run([llvm / "clang", "--target=arm-none-eabi", "-mcpu=cortex-m0", "-mthumb",
                    "-Oz", "-ffreestanding", "-DEMULATOR", "-nostdlib",
                    "-Wl,-Ttext=0x08000000,-e,tick", Path(__file__).with_name("skyfall-effects.c"),
                    "-o", elf], check=True)
    subprocess.run([llvm / "llvm-objcopy", "-O", "binary", "-j", ".text", elf, raw], check=True)
    symbols = subprocess.check_output([llvm / "llvm-nm", elf], text=True)
    functions = {name: int(addr, 16) for addr, kind, name in
                 (line.split() for line in symbols.splitlines()) if kind == "T"}
    code = raw.read_bytes()

# The model is loaded at a synthetic address, never inserted into the vendor image.
cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
base, stop, model = 0x1010210, 0x1010000, 0x08000000
cpu.mem_map(stop, 0x30000)
cpu.mem_write(base, factory[16:])
cpu.mem_map(model, 0x2000)
cpu.mem_write(model, code)
cpu.mem_map(0x20000, 0x50000)
state, pixels, positions = 0x20b48, 0x20b48 + 160, model + 4096
# Synthetic geometry, quarter-key units. No hardware scan matrix assumed.
points = [(4 + 4*x, 4*y) for y in range(6) for x in range(21)]
points += [(x, i*20//18) for x in (0, 88) for i in range(19)]
cpu.mem_write(positions, bytes(v for xy in points for v in xy))
print("Thumb code", len(code), "positions", 2*len(points), "state + frame", 160 + 492)

blocks = {}
executed = 0
def count(uc, address, size, _):
    global executed
    key = address, size
    if key not in blocks:
        data = uc.mem_read(address, size)
        n = i = 0
        while i < size:
            i += 4 if data[i+1] >= 0xe8 else 2
            n += 1
        blocks[key] = n
    executed += blocks[key]

def invoke(addr, *args):
    global executed
    executed = 0
    for i, arg in enumerate(args):
        cpu.reg_write(UC_ARM_REG_R0 + i, arg)
    cpu.reg_write(UC_ARM_REG_SP, 0x6ff00)
    cpu.reg_write(UC_ARM_REG_LR, stop | 1)
    cpu.emu_start(addr | 1, stop, count=3000000)
    assert cpu.reg_read(UC_ARM_REG_PC) == stop
    return executed

def reset(mode, radius=0, random=0):
    cpu.mem_write(state, bytes(944))
    cpu.mem_write(state+3, bytes([255,0,0, 0,255,0, 0,0,255]))
    cpu.mem_write(state+39, struct.pack("<7B4H2xI",mode,3,0,50,radius,10,random,10,15,120,0,42))
    cpu.mem_write(pixels+492, bytes([0xad])*292)

def press(key):
    return invoke(functions["press"], state, key)

def tick(linked=1):
    result = invoke(functions["tick"], state, positions, pixels, linked)
    assert cpu.mem_read(pixels+492,292) == bytes([0xad])*292
    return result

def color(i):
    return tuple(cpu.mem_read(pixels+i*3, 3))

# Run functional checks without Python callbacks on the hot path.
for mode in (1,2,3):
    reset(mode, 2 if mode == 2 else 0)
    press(0)
    tick()
    if mode != 2:
        assert color(0) == (128,0,0) and color(125) == (0,0,0)
    for _ in range(10):
        tick()
    assert color(1) == color(126) == (128,0,0) and color(125) == (0,0,0)
    if mode == 3:
        press(125)
    for _ in range(265 if mode != 2 else 20):
        tick()
    expected = (0,128,0) if mode == 3 else (0,0,0)
    assert all(color(i) == expected for i in range(164))
    reset(mode,random=1)
    for i in range(32):
        press(i)
    assert cpu.mem_read(state+156,1)[0] == 16
    cpu.mem_write(pixels+378,bytes([77])*114)
    tick(0)
    assert cpu.mem_read(pixels+378,114) == bytes([77])*114
    print("PASS",mode,"center, propagation, final color, bounded queue, independent strips")

cpu.hook_add(UC_HOOK_BLOCK, count)
cpu.ctl_flush_tb()
for mode in (1,2,3):
    for hits in (0,1,8,16):
        reset(mode, 3 if mode == 2 else 0)
        costs = [press(i*7) for i in range(hits)]
        frames = [tick() for _ in range(12)]
        assert min(frames) > 0
        print("model", mode, "hits", hits, "press max", max(costs,default=0),
              "tick range", min(frames), max(frames))

# Compare with the stock Shadow handler, identical CPU and instruction counter.
for hits in (0,1,8,16):
    cpu.mem_write(state, bytes(944))
    cpu.mem_write(0x21b70,b"\x01")
    cpu.mem_write(0x21a90,b"\x08")
    cpu.mem_write(0x20efa,b"\x08")
    for field, value in ((0x21,2),(0x41,4),(0x61,7)):
        cpu.mem_write(0x21a88+field+8,bytes([value]))
    cpu.mem_write(0x21a88+0x81+24,bytes([255,0,0]))
    invoke(base+0x9a58)
    for i in range(hits):
        invoke(base+0x6e0c,0,i,1)
    frames = [invoke(base+0x9994) for _ in range(30)]
    print("factory shadow",hits,"tick range",min(frames),max(frames))

# A real factory reset of the effect scratchpad must be followed by reinitialization.
# Only execute the factory LED reset in virtual memory, not a device reset.
cpu.mem_write(0x21b70,b"\x01")
cpu.mem_write(0x21a90,b"\x19")
cpu.mem_write(0x20efa,b"\x19")
reset(3)
press(0)
invoke(base+0x3c68)
assert cpu.mem_read(state,944) == bytes(944)
print("PASS factory lighting init clears all 944 bytes, custom state needs reinit")
for mode in (1,2,3):
    reset(mode, 2 if mode == 2 else 0)
    # The stock input handler for mode 25 does not trigger our code on its own.
    before = cpu.mem_read(state,944)
    for down in (1,0):
        invoke(base+0x6e0c,0,0,down)
    assert before == cpu.mem_read(state,944)
    press(0)
    for _ in range(11):
        tick()
    assert color(1) == (128,0,0)
    # Replay RGB through the factory drawing routine at a mapped key.
    cpu.mem_write(0x6ff00, struct.pack("<III",0,0,1))
    invoke(base+0x3cb0,0,1,100,color(1)[0])
    assert cpu.mem_read(0x20f07,3) == bytes(color(1))
    print("PASS mode",mode,"manual model dispatch and factory LED draw")

# Virtual routing only. Stop before hardware I/O. Never change factory bytes.
def route(uc, address, size, data):
    offset = address - base
    if offset == 0x6e0c:
        if uc.mem_read(0x21a90,1)[0] != 25 or not uc.reg_read(UC_ARM_REG_R0+2):
            return
        row = uc.reg_read(UC_ARM_REG_R0)
        col = uc.reg_read(UC_ARM_REG_R0+1)
        if row >= 6 or col >= 21:
            return
        target, args = "press", (state, row*21+col)
    else:
        target, args = "tick", (state,positions,pixels,1)
    for i,arg in enumerate(args):
        uc.reg_write(UC_ARM_REG_R0+i,arg)
    uc.reg_write(UC_ARM_REG_PC, functions[target] | 1)

for addr in (base+0x6e0c,base+0xa7e8):
    cpu.hook_add(UC_HOOK_CODE, route, begin=addr,end=addr)
cpu.ctl_flush_tb()
def dispatch():
    cpu.mem_write(0x20ef8,bytes([6]))
    cpu.reg_write(UC_ARM_REG_SP,0x6ff00)
    cpu.reg_write(UC_ARM_REG_LR,stop|1)
    cpu.emu_start(base+0x6b61,base+0x6b9c,count=1000000)
    assert cpu.reg_read(UC_ARM_REG_PC)==base+0x6b9c

for mode in (1,2,3):
    invoke(base+0x3c68)
    reset(mode,2 if mode==2 else 0)
    for down in (1,0):
        invoke(base+0x6e0c,0,0,down)
    assert cpu.mem_read(state+156,1)[0]==1
    for _ in range(11):
        dispatch()
    assert color(1)==(128,0,0)
    # Stock streaming has priority. No model tick while the stream flag is set.
    before = cpu.mem_read(state,944)
    cpu.mem_write(0x2011c,bytes([1,0,0,0]))
    dispatch()
    assert cpu.mem_read(state,944)==before
    cpu.mem_write(0x2011c,bytes(4))
    print("PASS virtual dispatch",mode,"press/release, animation, 0F priority")

# Switch to factory Shadow, keeping both virtual callbacks installed.
invoke(base+0x3c68)
cpu.mem_write(0x21a90,b"\x08")
cpu.mem_write(0x20efa,b"\x08")
invoke(base+0x9a58)
invoke(base+0x6e0c,0,0,1)
for _ in range(3):
    dispatch()
assert cpu.mem_read(0x20f03,1)[0] != 0
assert cpu.mem_read(base,len(factory)-16)==factory[16:]
print("PASS return to factory Shadow, original image unchanged")
