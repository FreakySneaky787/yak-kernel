#!/usr/bin/env python3
"""A DNS server over TCP for the tests of chapter 33 (RFC 1035 4.2.2: every message has its length in two bytes in front).

QEMU starts it for every connection from the guest to 10.0.2.102 port 53 (`guestfwd` in run-qemu.sh): the queries come in on standard
input, the responses go out on standard output. It is written with Python's `struct` and has nothing in common with the code of the
course that reads its answers - which is the point: a second implementation of the format.

  yak.test        A 10.0.2.101, ttl 300
  www.yak.test    CNAME yak.test (and the A record of yak.test - its name is a pointer into the CNAME's data)
  big.yak.test    five A records (and no flag TC; a reader must take the first)
  trunc.yak.test  no records, flag TC set ("ask again over TCP" - which is what this already is: the test for the flag)
  loop.yak.test   a CNAME whose name is a pointer that points to itself: a reader that follows it blindly never ends
  other types for a name above: no records (NODATA); any other name: NXDOMAIN
"""
import struct
import sys

NAMES = {"yak.test", "www.yak.test", "big.yak.test", "trunc.yak.test", "loop.yak.test"}


def read_exactly(n):
    data = b""
    while len(data) < n:
        piece = sys.stdin.buffer.read(n - len(data))
        if not piece:
            return None
        data += piece
    return data


def name_wire(name):
    return b"".join(bytes([len(p)]) + p.encode() for p in name.split(".")) + b"\0"


def record(owner, rtype, data, ttl=300):
    return owner + struct.pack("!HHIH", rtype, 1, ttl, len(data)) + data


def answer(query):
    ident, flags, qd = struct.unpack("!HHH", query[:6])
    # the question: a name, type, class
    at, labels = 12, []
    while query[at]:
        labels.append(query[at + 1:at + 1 + query[at]].decode().lower())
        at += 1 + query[at]
    qname = ".".join(labels)
    qtype = struct.unpack("!H", query[at + 1:at + 3])[0]
    question = query[12:at + 5]
    answers, rcode, tc = [], 0, 0
    pointer_to_question = b"\xc0\x0c"
    if qname not in NAMES:
        rcode = 3
    elif qtype == 1:
        if qname == "yak.test":
            answers.append(record(pointer_to_question, 1, bytes([10, 0, 2, 101])))
        elif qname == "www.yak.test":
            cname_data_at = 12 + len(question) + 12  # where the data of the CNAME will be: after the question and the CNAME's owner/type/...
            answers.append(record(pointer_to_question, 5, name_wire("yak.test")))
            answers.append(record(struct.pack("!H", 0xC000 | cname_data_at), 1, bytes([10, 0, 2, 101])))
        elif qname == "big.yak.test":
            for i in range(5):
                answers.append(record(pointer_to_question, 1, bytes([10, 0, 2, 101 + i])))
        elif qname == "trunc.yak.test":
            tc = 1
        elif qname == "loop.yak.test":
            # the data of the CNAME is a pointer to the data itself
            at_data = 12 + len(question) + 12
            answers.append(record(pointer_to_question, 5, struct.pack("!H", 0xC000 | at_data)))
    header = struct.pack("!HHHHHH", ident, 0x8000 | 0x0100 | 0x0080 | (tc << 9) | rcode, 1, len(answers), 0, 0)
    return header + question + b"".join(answers)


while True:
    length = read_exactly(2)
    if length is None:
        break
    query = read_exactly(struct.unpack("!H", length)[0])
    if query is None:
        break
    response = answer(query)
    sys.stdout.buffer.write(struct.pack("!H", len(response)) + response)
    sys.stdout.buffer.flush()
