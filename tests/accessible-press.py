#!/usr/bin/env python3
"""Linux accessibility check: python3 tests/accessible-press.py BINARY

Lists and presses elements over AT-SPI, as agents and screen readers do. Uses Xvfb, its own D-Bus
session, a temporary home and scripts/demo-hub.py; no live Pi session or display is used.
Needs Xvfb, xdotool, dbus-run-session, at-spi2-core and python-gobject.
"""
import os
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
OPEN = 'devbox:a1b2c3d4-0000-4000-8000-000000000001'


def start_display():
    read, write = os.pipe()
    server = subprocess.Popen(
        ['Xvfb', '-displayfd', str(write), '-screen', '0', '1440x960x24', '-nolisten', 'tcp',
         '-extension', 'GLX'], pass_fds=[write], stderr=subprocess.DEVNULL)
    os.close(write)
    with os.fdopen(read) as pipe:
        return server, ':' + pipe.readline().strip()


def private_env(home):
    """The environment for the bus, the services it starts and the app.

    With the caller's runtime directory, a second accessibility bus replaces the socket of the
    caller's own session.
    """
    outside = ('DISPLAY', 'WAYLAND_DISPLAY', 'AT_SPI_BUS_ADDRESS', 'DBUS_SESSION_BUS_ADDRESS')
    env = {name: value for name, value in os.environ.items() if name not in outside}
    env |= {'HOME': str(home), 'ACCESSIBLE_PRESS_HOME': str(home)}
    for name in ('CONFIG', 'DATA', 'STATE', 'CACHE', 'RUNTIME'):
        path = home / name.lower()
        path.mkdir(mode=0o700)
        env['XDG_RUNTIME_DIR' if name == 'RUNTIME' else f'XDG_{name}_HOME'] = str(path)
    return env


def start_app(binary, home, display):
    config = home / 'config/pi-desktop'
    config.mkdir()
    (config / 'hub').write_text(os.uname().nodename + '\n')
    env = {**os.environ, 'DISPLAY': display, 'LIBGL_ALWAYS_SOFTWARE': '1',
           'PI_DESKTOP_PI': str(REPO / 'scripts/demo-hub.py')}
    return subprocess.Popen([binary, '--session', OPEN], env=env, start_new_session=True)


class App:
    def __init__(self, atspi, pid, display):
        self.atspi, self.pid, self.display = atspi, pid, display

    def elements(self):
        """Every element of the app as (role, name, accessible)."""
        desktop = self.atspi.get_desktop(0)
        apps = [desktop.get_child_at_index(i) for i in range(desktop.get_child_count())]
        stack = [app for app in apps if app and app.get_process_id() == self.pid]
        found = []
        while stack:
            node = stack.pop()
            found.append((node.get_role_name(), node.get_name() or '', node))
            stack += [c for i in range(node.get_child_count()) if (c := node.get_child_at_index(i))]
        return found

    def find(self, name, role=None):
        for found_role, found, node in self.elements():
            if found == name and role in (None, found_role):
                return node
        return None

    def wait(self, what, check):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            try:
                if value := check():
                    return value
            except self.atspi_error():
                pass  # The element was redrawn while it was read.
            time.sleep(0.2)
        names = sorted({(role, name) for role, name, _ in self.elements() if name})
        raise AssertionError(f'{what}; elements: {names}')

    @staticmethod
    def atspi_error():
        from gi.repository import GLib
        return GLib.Error

    def press(self, name):
        node = self.wait(f'no element {name!r}', lambda: self.find(name))
        assert node.get_n_actions() > 0, f'{name!r} offers no action'
        node.do_action(0)

    def selected(self, name):
        node = self.find(name)
        return node and node.get_state_set().contains(self.atspi.StateType.SELECTED)

    def key(self, keys):
        subprocess.run(['xdotool', 'key', keys], check=True,
                       env={**os.environ, 'DISPLAY': self.display})


def check(app):
    first, second = '1  Add rate limiting to the API', '2  Fix flaky checkout test'
    app.wait('session rows', lambda: app.find(first) and app.find(second))
    pressable = app.wait('the element list', lambda: [
        (role, name, node.get_description())
        for role, name, node in app.elements() if node.get_n_actions()])
    for role, name, description in sorted(pressable):
        print(f'  {role:16} {name}  [{description}]')
    unnamed = [role for role, name, _ in pressable if not name]
    assert not unnamed, f'pressable elements without a name: {unnamed}'

    app.press(second)
    app.wait('a pressed session row opens its session', lambda: app.selected(second))
    print('ok: session row')
    app.press('New session on laptop')
    app.wait('the icon button opens the New session page', lambda: app.find('Create'))
    print('ok: icon button')
    app.press(first)
    app.wait('back to the first session', lambda: app.selected(first))

    app.key('F2')
    app.wait('rename dialog', lambda: app.find('Rename'))
    app.press(second)
    time.sleep(1)
    assert app.find('Rename'), 'a press behind the dialog closed it'
    assert not app.selected(second), 'a press reached a row behind the dialog'
    app.press('Cancel')
    app.wait('dialog closed', lambda: not app.find('Rename'))
    app.press(second)
    app.wait('the row works again', lambda: app.selected(second))
    print('ok: row behind a dialog')

    def laptops():
        return sum(name == 'laptop' for _, name, _ in app.elements())

    before = laptops()
    app.key('ctrl+l')
    app.key('d')
    app.wait('a machine listed at two search ranks has two headers',
             lambda: laptops() == before + 2)
    print('ok: repeated machine header')


def main(binary, home):
    server, display = start_display()
    subprocess.run(['busctl', '--user', '--address=' + os.environ['DBUS_SESSION_BUS_ADDRESS'],
                    'set-property', 'org.a11y.Bus', '/org/a11y/bus', 'org.a11y.Status',
                    'IsEnabled', 'b', 'true'], check=True)
    app = start_app(binary, home, display)
    try:
        import gi
        gi.require_version('Atspi', '2.0')
        from gi.repository import Atspi
        check(App(Atspi, app.pid, display))
    finally:
        os.killpg(app.pid, signal.SIGKILL)
        app.wait()
        server.terminate()
        server.wait()


def run_on_private_bus():
    with tempfile.TemporaryDirectory(prefix='accessible-press-') as home:
        command = ['dbus-run-session', '--', sys.executable, *sys.argv]
        return subprocess.run(command, env=private_env(Path(home))).returncode


if __name__ == '__main__':
    if home := os.environ.get('ACCESSIBLE_PRESS_HOME'):
        main(os.path.abspath(sys.argv[1]), Path(home))
    else:
        sys.exit(run_on_private_bus())
