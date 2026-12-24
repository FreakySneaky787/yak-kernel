#!/usr/bin/env python3
"""Messages of DNS (RFC 1035) for the tests of chapter 33, made with Python's `struct` - an implementation that has nothing in common
with `user/src/dns.rs`, which the tests check against these bytes. Run it in this folder: it writes `dns-vectors.txt`, a line
`name hex` for each message. A comment in the line before each says what it is."""
import struct


def name_wire(name):
    return b"".join(bytes([len(p)]) + p.encode() for p in name.rstrip(".").split(".")) + b"\0"


def header(ident, flags, qd, an):
    return struct.pack("!HHHHHH", ident, flags, qd, an, 0, 0)


def question(name, qtype=1, qclass=1):
    return name_wire(name) + struct.pack("!HH", qtype, qclass)


def rr(owner, rtype, data, ttl=300, rclass=1):
    return owner + struct.pack("!HHIH", rtype, rclass, ttl, len(data)) + data


QR, RD, RA = 0x8000, 0x0100, 0x0080
PTR_Q = b"\xc0\x0c"  # a pointer to the name of the question (it starts at byte 12)
V = {}


def add(name, comment, data):
    V[name] = (comment, data)


add("query_example", "the query for example.org, type A, id 0x1234, recursion desired",
    header(0x1234, RD, 1, 0) + question("example.org"))
add("query_aaaa", "the same for type AAAA (28)", header(0x1234, RD, 1, 0) + question("example.org", 28))
q = header(0x1234, QR | RD | RA, 1, 1) + question("example.org") + rr(PTR_Q, 1, bytes([93, 184, 216, 34]), 3600)
add("response_a", "the response: example.org is 93.184.216.34, ttl 3600, the owner of the record is a pointer", q)
# www.yak.test is an alias for yak.test (what servers/dnsd.py and `build_response` make): the A record's owner points into the CNAME's data
qn = question("www.yak.test")
cname = rr(PTR_Q, 5, name_wire("yak.test"))
data_at = 12 + len(qn) + 12  # the data of the CNAME: after the question, and the owner (2), type, class, ttl, length (10)
a = rr(struct.pack("!H", 0xC000 | data_at), 1, bytes([10, 0, 2, 101]))
add("query_www_yak", "the query for www.yak.test, id 0x0102", header(0x0102, RD, 1, 0) + qn)
add("response_alias", "www.yak.test CNAME yak.test, yak.test A 10.0.2.101 (owner: a pointer to the data of the CNAME), ttl 300",
    header(0x0102, QR | RD | RA, 1, 2) + qn + cname + a)
# a CNAME whose data ends in a pointer (a label and a pointer into the question)
qn = question("www.example.org")
cname = rr(PTR_Q, 5, b"\x03web" + b"\xc0\x10")  # web + the name that starts at byte 16: example.org
a = rr(struct.pack("!H", 0xC000 | (12 + len(qn) + 12)), 1, bytes([10, 1, 2, 3]))
add("response_alias_pointer", "www.example.org CNAME web.example.org (the data is a label and a pointer), web.example.org A 10.1.2.3",
    header(0x0001, QR | RD | RA, 1, 2) + qn + cname + a)
qn = question("example.org")
add("response_nxdomain", "RCODE 3: no such name", header(0x1234, QR | RD | RA | 3, 1, 0) + qn)
add("response_servfail", "RCODE 2: server failure", header(0x1234, QR | RD | RA | 2, 1, 0) + qn)
add("response_refused", "RCODE 5: refused", header(0x1234, QR | RD | RA | 5, 1, 0) + qn)
add("response_truncated", "TC set: the answer did not fit", header(0x1234, QR | RD | RA | 0x0200, 1, 0) + qn)
add("response_nodata", "the name exists, no records (a query of another type)", header(0x1234, QR | RD | RA, 1, 0) + qn)
other = rr(name_wire("other.example.org"), 1, bytes([1, 1, 1, 1]))
add("response_other_name_first", "a record about another name first, then ours",
    header(0x1234, QR | RD | RA, 1, 2) + qn + other + rr(PTR_Q, 1, bytes([93, 184, 216, 34])))
add("response_aaaa_only", "only an AAAA record (16 bytes of data)",
    header(0x1234, QR | RD | RA, 1, 1) + qn + rr(PTR_Q, 28, bytes(range(16))))
add("response_wrong_id", "id 0x1235", header(0x1235, QR | RD | RA, 1, 1) + qn + rr(PTR_Q, 1, bytes([1, 2, 3, 4])))
add("response_not_a_response", "QR is 0: a query", header(0x1234, RD, 1, 1) + qn + rr(PTR_Q, 1, bytes([1, 2, 3, 4])))
add("response_other_question", "the question is about example.com",
    header(0x1234, QR | RD | RA, 1, 1) + question("example.com") + rr(PTR_Q, 1, bytes([1, 2, 3, 4])))
add("response_no_question", "QDCOUNT 0", header(0x1234, QR | RD | RA, 0, 1) + rr(b"\x07example\x03org\x00", 1, bytes([1, 2, 3, 4])))
add("response_uppercase", "the question comes back in capitals (a server may do that): 0x20 mixing",
    header(0x1234, QR | RD | RA, 1, 1) + question("EXAMPLE.Org") + rr(PTR_Q, 1, bytes([93, 184, 216, 34])))
# pointers that must not be followed
fwd = header(0x1234, QR | RD | RA, 1, 1) + qn + rr(b"\xc0\xff", 1, bytes([1, 2, 3, 4]))
add("response_pointer_forward", "the owner is a pointer to byte 255, behind itself", fwd)
me = 12 + len(qn)
add("response_pointer_self", "the owner is a pointer to itself",
    header(0x1234, QR | RD | RA, 1, 1) + qn + rr(struct.pack("!H", 0xC000 | me), 1, bytes([1, 2, 3, 4])))
add("response_label_bits_01", "a label byte 0x40 (the bits 01 are reserved)",
    header(0x1234, QR | RD | RA, 1, 1) + qn + rr(b"\x40abc\x00", 1, bytes([1, 2, 3, 4])))
add("response_label_bits_10", "a label byte 0x80 (the bits 10 are reserved)",
    header(0x1234, QR | RD | RA, 1, 1) + qn + rr(b"\x80\x00", 1, bytes([1, 2, 3, 4])))
good = header(0x1234, QR | RD | RA, 1, 1) + qn + rr(PTR_Q, 1, bytes([93, 184, 216, 34]))
add("response_rdlength_too_long", "RDLENGTH 200, and the message ends", good[:-6] + struct.pack("!H", 200) + bytes([93, 184, 216, 34]))
add("response_cut_in_question", "cut in the middle of the question", good[:20])
add("response_cut_in_header", "11 bytes", good[:11])
# a chain of ten CNAMEs: n0 -> n1 -> ... -> n10; the reader must give up
chain = header(0x1234, QR | RD | RA, 1, 10) + question("n0.test")
for i in range(10):
    chain += rr(name_wire(f"n{i}.test"), 5, name_wire(f"n{i + 1}.test"))
add("response_cname_chain_10", "ten CNAMEs in a row: more than a client follows", chain)
chain = header(0x1234, QR | RD | RA, 1, 3) + question("n0.test")
for i in range(2):
    chain += rr(name_wire(f"n{i}.test"), 5, name_wire(f"n{i + 1}.test"))
chain += rr(name_wire("n2.test"), 1, bytes([7, 7, 7, 7]))
add("response_cname_chain_2", "n0.test -> n1.test -> n2.test A 7.7.7.7 (the records in the order of the chain)", chain)
# a message whose answer comes with a class that is not IN
add("response_class_ch", "class CH (3): not Internet",
    header(0x1234, QR | RD | RA, 1, 1) + qn + rr(PTR_Q, 1, bytes([1, 2, 3, 4]), rclass=3))
with open("dns-vectors.txt", "w") as f:
    for name, (comment, data) in V.items():
        f.write(f"# {comment}\n{name} {data.hex()}\n")
