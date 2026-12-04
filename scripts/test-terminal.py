#!/usr/bin/env python3
"""Finite Linux PTY integration test; never changes the real user's preferences."""
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / 'target/release/ascii-eye'
CSI = re.compile(rb'\x1b\[([0-9;?]*)([@-~])')


class Terminal:
    def __init__(self, env, args=()):
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 120, 0, 0))
        self.before = termios.tcgetattr(self.slave)
        self.proc = subprocess.Popen([str(BIN), '--no-blink', *args],
                                     stdin=self.slave, stdout=self.slave, stderr=self.slave,
                                     env=env, start_new_session=True)
        self.pending = b''
        self.raw = bytearray()
        self.screen = [[(' ', (0, 0, 0)) for _ in range(120)] for _ in range(40)]
        self.row = self.col = 0
        self.color = (0, 0, 0)

    def parse(self, data):
        self.raw.extend(data)
        self.pending += data
        while self.pending:
            if self.pending[0] == 27:
                match = CSI.match(self.pending)
                if not match:
                    # All application control sequences are CSI; wait for a split read.
                    if len(self.pending) < 40:
                        break
                    raise AssertionError('Unexpected escape sequence: ' + repr(self.pending[:40]))
                param, command = match.groups()
                self.pending = self.pending[match.end():]
                if command == b'H':
                    nums = [int(n) for n in param.split(b';')]
                    self.row, self.col = nums[0] - 1, nums[1] - 1
                elif command == b'm' and param.startswith(b'38;2;'):
                    self.color = tuple(map(int, param.split(b';')[2:]))
                elif command == b'J' and param == b'2':
                    self.screen = [[(' ', (0, 0, 0)) for _ in range(120)] for _ in range(40)]
            else:
                value = self.pending[0]
                self.pending = self.pending[1:]
                assert 32 <= value <= 126, ('non-printable art', value)
                if 0 <= self.row < 40 and 0 <= self.col < 120:
                    self.screen[self.row][self.col] = (chr(value), self.color)
                self.col += 1

    def pump(self, seconds=0.15):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            ready, _, _ = select.select([self.master], [], [], max(0, end-time.monotonic()))
            if ready:
                self.parse(os.read(self.master, 65536))

    def send(self, data):
        os.write(self.master, data)
        self.pump()

    def text(self):
        return '\n'.join(''.join(c[0] for c in row) for row in self.screen)

    def eye(self):
        return tuple(tuple(row) for row in self.screen[9:37])

    def finish(self, key=b'q'):
        self.send(key)
        self.proc.wait(timeout=3)
        self.pump(0.05)
        assert self.proc.returncode == 0
        assert termios.tcgetattr(self.slave) == self.before, 'termios not restored'
        for seq in [b'\x1b[?1003l', b'\x1b[?1006l', b'\x1b[?25h', b'\x1b[?1049l', b'\x1b[?7h']:
            assert seq in self.raw, ('cleanup missing', seq)
        self.close()

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=3)
        for fd in (self.master, self.slave):
            try:
                os.close(fd)
            except OSError:
                pass


def main():
    with tempfile.TemporaryDirectory(prefix='ascii-eye-pty-') as tmp:
        env = dict(os.environ, XDG_CONFIG_HOME=tmp, TERM='xterm-256color')
        for color in ['#EB2030', '#12ABEF', '#00FF00', '#FF8000', '#000000', '#FFFFFF']:
            result = subprocess.run([str(BIN), '--snapshot', '--color', color, '--aspect', '2.1'],
                                    env=env, capture_output=True, timeout=3, check=True)
            lines = result.stdout.splitlines()
            assert len(lines) == 40 and all(len(line) == 120 for line in lines)
            assert all(32 <= byte <= 126 for line in lines for byte in line)
        bad = subprocess.run([str(BIN), '--snapshot', '--color', '#GG0000'],
                             env=env, capture_output=True, timeout=3)
        assert bad.returncode == 1 and b'Invalid color' in bad.stderr
        print('PASS: six snapshots are 120x40 printable ASCII; invalid CLI rejected')
        app = Terminal(env)
        try:
            app.pump(0.3)
            original = app.eye()
            app.send(b's')
            assert 'SETTINGS' in app.text()
            app.send(b'#12AB')
            app.send(b'\r')
            assert 'SETTINGS' in app.text() and 'Invalid color' in app.text()
            app.send(b'EF')
            assert '#12ABEF' in app.text() and app.eye() != original, 'no live iris preview'
            app.send(b'\x7f')
            assert 'Invalid color' in app.text()
            app.send(b'F\r')
            assert 'SETTINGS' not in app.text() and 'Color saved' in app.text()
            config = Path(tmp) / 'ascii-eye/color'
            assert config.read_text().strip() == '#12ABEF'
            app.pump(0.2)
            centered = app.eye()
            app.send(b'\x1b[<35;112;7M')
            app.pump(0.45)
            assert app.eye() != centered, 'tracking failed after menu'
            # Cancel preview restores the committed color without changing config.
            app.send(b's')
            app.send(b'#FF8000')
            assert '#FF8000' in app.text()
            app.send(b'\x1b')
            assert 'SETTINGS' not in app.text() and '#12ABEF' in app.text()
            assert config.read_text().strip() == '#12ABEF'
            app.finish()
            print('PASS: settings, invalid input, backspace, live preview, save, cancel, tracking, q, terminal cleanup')
        finally:
            app.close()
        for args, expected in [((), '#12ABEF'), (('--color', '#765432'), '#765432')]:
            app = Terminal(env, args)
            try:
                app.pump(0.25)
                assert expected in app.text(), 'preference/CLI priority failed'
                app.send(b's')
                app.finish(b'\x03')
            finally:
                app.close()
        config.write_text('broken config')
        app = Terminal(env)
        try:
            app.pump(0.25)
            assert '#EB2030' in app.text()
            app.finish()
        finally:
            app.close()
        print('PASS: persistence restart, CLI priority, corrupt config fallback, Ctrl-C cleanup in settings')


if __name__ == '__main__':
    main()
