#!/bin/sh
# A web server for the tests of chapter 33. QEMU starts it for every connection from the guest to 10.0.2.101 port 80 (`guestfwd` in
# run-qemu.sh): the request comes in on standard input, the response goes out on standard output, and when the script ends QEMU closes
# the connection. HTTP/1.0 only, one request per connection - which is all a client that says `Connection: close` needs.
#
#   /          200, 20 bytes with Content-Length
#   /host      200, the Host header of the request as the body (it shows what the client sent)
#   /big       200, 3000 lines (the numbers 1 to 3000), Content-Length: 13893
#   /nolength  200 with no Content-Length: the body ends when the connection closes
#   /short     200 with Content-Length: 100, but only 10 bytes are sent and the connection closes
#   /moved     301 with a Location header
#   /chunked   200 with Transfer-Encoding: chunked (which the client does not decode)
#   anything else: 404
IFS= read -r request_line || exit 0
request_line=${request_line%"$(printf '\r')"}
host=
while IFS= read -r line; do
    line=${line%"$(printf '\r')"}
    [ -z "$line" ] && break
    case $line in
        [Hh]ost:*) host=${line#*:}; host=${host# } ;;
    esac
done
set -- $request_line
path=$2
crlf() { printf '%s\r\n' "$1"; }
head() { crlf "HTTP/1.0 $1"; crlf "Server: yak-test"; }
case $path in
    /)
        head "200 OK"; crlf "Content-Type: text/plain"; crlf "Content-Length: 20"; crlf ""
        printf 'hello from the host\n' ;;
    /host)
        body="Host: $host"
        head "200 OK"; crlf "Content-Type: text/plain"; crlf "Content-Length: $((${#body} + 1))"; crlf ""
        printf '%s\n' "$body" ;;
    /big)
        body=$(seq 1 3000)
        head "200 OK"; crlf "Content-Type: text/plain"; crlf "Content-Length: $((${#body} + 1))"; crlf ""
        printf '%s\n' "$body" ;;
    /nolength)
        head "200 OK"; crlf "Content-Type: text/plain"; crlf ""
        printf 'the end of this body is the end of the connection\n' ;;
    /short)
        head "200 OK"; crlf "Content-Length: 100"; crlf ""
        printf 'only ten..' ;;
    /moved)
        head "301 Moved Permanently"; crlf "Location: /"; crlf "Content-Length: 0"; crlf "" ;;
    /chunked)
        head "200 OK"; crlf "Transfer-Encoding: chunked"; crlf ""
        printf '5\r\nhello\r\n0\r\n\r\n' ;;
    *)
        head "404 Not Found"; crlf "Content-Length: 9"; crlf ""
        printf 'not here\n' ;;
esac
