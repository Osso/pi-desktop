"""Test-only lt api adapter for the Rust loopback fixture."""
import argparse
import http.client
import json
import os
import sys

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('address')
parser.add_argument('--actor', required=True, choices=['pi-desktop'])
parser.add_argument('command', choices=['api'])
parser.add_argument('method', choices=['DELETE', 'GET', 'PATCH', 'POST'])
parser.add_argument('route')
parser.add_argument('--status', action='store_true', required=True)
parser.add_argument('--data', choices=['-'])
args = parser.parse_args()
assert 'LT_DB' not in os.environ
assert args.address.startswith('127.0.0.1:')
conn = http.client.HTTPConnection(args.address)
body = sys.stdin.buffer.read() if args.data else None
try:
    conn.request(args.method, args.route, body)
    response = conn.getresponse()
    data = response.read()
except (OSError, http.client.HTTPException) as error:
    print(f'Error: no complete answer from the server: {error}', file=sys.stderr)
    sys.exit(4)
status = f'HTTP {response.status} {response.reason}'
if not 200 <= response.status < 300:
    delay = response.getheader('Retry-After')
    if delay:
        status += f' (Retry-After: {delay})'
    message = json.loads(data)['error'] if data else ''
    sys.exit(f'Error: {status}: {message}')
sys.stdout.buffer.write(data)
print(status, file=sys.stderr)
