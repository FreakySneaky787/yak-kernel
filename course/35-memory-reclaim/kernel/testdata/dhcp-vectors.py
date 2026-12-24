import struct
def msg(op, xid, flags, ciaddr, yiaddr, siaddr, mac, options, pad=300):
    b = struct.pack("!BBBBIHH4s4s4s4s", op, 1, 6, 0, xid, 0, flags, ciaddr, yiaddr, siaddr, b"\0\0\0\0")
    b += mac + b"\0"*10 + b"\0"*64 + b"\0"*128 + b"\x63\x82\x53\x63" + options
    return b.ljust(pad, b"\0")
mac = bytes.fromhex("525400123456")
disc = msg(1, 0x12345678, 0x8000, b"\0"*4, b"\0"*4, b"\0"*4, mac, bytes([53,1,1, 55,4,1,3,6,51, 255]))
req = msg(1, 0x12345678, 0x8000, b"\0"*4, b"\0"*4, b"\0"*4, mac, bytes([53,1,3, 50,4,10,0,2,15, 54,4,10,0,2,2, 55,4,1,3,6,51, 255]))
offer = msg(2, 0x12345678, 0x8000, b"\0"*4, bytes([10,0,2,15]), bytes([10,0,2,2]), mac,
  bytes([53,1,2, 54,4,10,0,2,2, 51,4,0,1,81,128, 1,4,255,255,255,0, 3,4,10,0,2,2, 6,4,10,0,2,3, 255]))
ack = msg(2, 0x12345678, 0x8000, b"\0"*4, bytes([10,0,2,15]), bytes([10,0,2,2]), mac,
  bytes([53,1,5, 54,4,10,0,2,2, 51,4,0,1,81,128, 1,4,255,255,255,0, 3,4,10,0,2,2, 6,8,10,0,2,3,8,8,8,8, 255]))
nak = msg(2, 0x12345678, 0, b"\0"*4, b"\0"*4, b"\0"*4, mac, bytes([53,1,6, 54,4,10,0,2,2, 255]))

# ---- the files next to this one: the messages without their trailing zeros, and the frame of the DISCOVER ----
def trim(b):
    h = b.hex().rstrip("0")
    return h + "0" if len(h) % 2 else h
def csum(data):
    if len(data) % 2: data += b"\0"
    s = sum(struct.unpack("!%dH" % (len(data) // 2), data))
    while s >> 16: s = (s & 0xFFFF) + (s >> 16)
    return (~s) & 0xFFFF
def udp(src, dst, sport, dport, data):
    h = struct.pack("!HHHH", sport, dport, 8 + len(data), 0)
    pseudo = src + dst + struct.pack("!BBH", 0, 17, 8 + len(data))
    c = csum(pseudo + h + data) or 0xFFFF
    return struct.pack("!HHHH", sport, dport, 8 + len(data), c) + data
def ipv4(src, dst, proto, ident, payload):
    h = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(payload), ident, 0x4000, 64, proto, 0, src, dst)
    return h[:10] + struct.pack("!H", csum(h)) + h[12:] + payload
def frame(dst, src, payload):
    return dst + src + b"\x08\x00" + payload
if __name__ == "__main__":
    import sys
    out = sys.argv[1] if len(sys.argv) > 1 else "."
    for name, data in [("discover", disc), ("request", req), ("offer", offer), ("ack", ack), ("nak", nak)]:
        open(f"{out}/dhcp-{name}.hex", "w").write(trim(data) + "\n")
    f = frame(b"\xff" * 6, mac, ipv4(b"\0" * 4, b"\xff" * 4, 17, 1, udp(b"\0" * 4, b"\xff" * 4, 68, 67, disc)))
    open(f"{out}/dhcp-discover-frame.hex", "w").write(f.hex() + "\n")
