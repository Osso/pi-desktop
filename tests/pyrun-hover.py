#!/usr/bin/env python3
"""Linux visual regression: PYTHONPATH=<desktop-control/scripts> python3 tests/pyrun-hover.py BINARY

Uses PrivateDisplay, grim, wlrctl and tesseract. No live Pi session or display is used.
"""
import csv
import io
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from threading import Thread

from private_display import PrivateDisplay

HUB = Path(__file__).resolve().parent / 'fixtures/fake_pi_server.py'
FINISHED = 'Finished 2023-11-14 22:13:24'


def start_fixture(root, executable):
    machine = socket.gethostname()
    session = {'sessionId': 'hover', 'name': 'Tool history', 'cwd': '/fixture', 'status': 'running',
               'owner': 'server', 'attachment': 'rpc', 'runtimeInstanceId': 'hover-worker'}
    call = {'type': 'toolCall', 'id': 'call', 'name': 'pyrun_eval', 'arguments': {'code': 'import time'}}
    messages = [{'role': 'assistant', 'content': [call], 'timestamp': 1700000002000},
                {'role': 'toolResult', 'toolCallId': 'call', 'toolName': 'pyrun_eval',
                 'content': [{'type': 'text', 'text': 'ok'}], 'timestamp': '2023-11-14T16:13:24-06:00'}]
    state = root / 'fixture.json'
    state.write_text(json.dumps({'hub': machine, 'machines': {machine: {
        'sessions': [session], 'messages': {'hover': messages}}}}))
    # Only the startup probe uses the socket. All session traffic goes to the stdio fixture.
    sock = root / 'hello.sock'
    launcher = root / 'launch'
    launcher.write_text(f'''#!{sys.executable}
import os
from pathlib import Path
config = Path(os.environ['XDG_CONFIG_HOME']) / 'pi-desktop'
config.mkdir()
(config / 'hub').write_text({machine!r} + '\\n')
server = Path(os.environ['XDG_RUNTIME_DIR']) / 'pi'
server.mkdir()
(server / 'server.sock').symlink_to({str(sock)!r})
os.environ.update(PI_DESKTOP_PI={str(HUB)!r}, FAKE_PI_STATE={str(state)!r}, TZ='UTC')
os.execv({executable!r}, [{executable!r}, '--session', {machine + ':hover'!r}])
''')
    launcher.chmod(0o700)
    return launcher, sock


def answer_hello(server):
    with server.accept()[0] as client:
        hello = json.loads(client.makefile('rb').readline())
        assert hello['type'] == 'hello'
        reply = {'type': 'response', 'id': hello['id'], 'command': 'hello',
                 'success': True, 'data': {'version': 1}}
        client.sendall((json.dumps(reply) + '\n').encode())


def screen_words(env):
    png = subprocess.check_output(['grim', '-'], env=env, timeout=5)
    tsv = subprocess.run(['tesseract', 'stdin', 'stdout', '--psm', '11', 'tsv'],
                         input=png, capture_output=True, check=True, timeout=8).stdout.decode()
    return [r for r in csv.DictReader(io.StringIO(tsv), delimiter='\t') if r['text'].strip()]


def wait_for(env, text):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        words = screen_words(env)
        visible = ' '.join(w['text'] for w in words)
        if text in visible:
            return words
    raise AssertionError(f'{text!r} not visible: {visible}')


def check_hover(env):
    words = wait_for(env, 'import time')
    assert FINISHED not in ' '.join(w['text'] for w in words)
    word, = [w for w in words if w['text'] == 'import']
    x = int(word['left']) + int(word['width']) // 2
    y = int(word['top']) + int(word['height']) // 2
    for dx, dy in [(-5000, -5000), (x, y)]:
        subprocess.run(['wlrctl', 'pointer', 'move', str(dx), str(dy)], env=env, check=True, timeout=5)
    wait_for(env, FINISHED)
    print(f'Hover over collapsed Pyrun preview: {FINISHED}')


if __name__ == '__main__':
    binary, = sys.argv[1:]
    # Keep /proc/<pid>/exe usable when testing a running image that has been replaced on disk.
    with tempfile.TemporaryDirectory(prefix='pyrun-hover-') as d, socket.socket(socket.AF_UNIX) as server:
        root = Path(d)
        launcher, sock = start_fixture(root, os.path.abspath(binary))
        server.bind(str(sock))
        server.listen(1)
        server.settimeout(25)
        Thread(target=answer_hello, args=(server,), daemon=True).start()
        with PrivateDisplay(root / 'display', app=launcher) as private_env:
            check_hover(private_env)
