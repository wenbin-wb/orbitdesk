import fcntl
import os
import pty
import select
import signal
import struct
import sys
import termios


def set_window_size(fd, cols, rows):
    size = struct.pack("HHHH", rows, cols, 0, 0)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, size)


def write_all(fd, data):
    while data:
        written = os.write(fd, data)
        data = data[written:]


def main():
    if len(sys.argv) < 4:
        return 2
    cols = max(20, min(500, int(sys.argv[1])))
    rows = max(5, min(300, int(sys.argv[2])))
    command = sys.argv[3:]
    child_pid, fd = pty.fork()
    if child_pid == 0:
        try:
            os.execvp(command[0], command)
        except Exception as error:
            os.write(2, ("pty exec failed: %s\n" % error).encode("utf-8", "replace"))
            os._exit(127)

    set_window_size(fd, cols, rows)
    stdin_fd = sys.stdin.buffer.fileno()
    stdout = sys.stdout.buffer
    pending = bytearray()

    def forward_signal(signum, _frame):
        try:
            os.kill(child_pid, signum)
        except ProcessLookupError:
            pass
        raise SystemExit(128 + signum)

    signal.signal(signal.SIGTERM, forward_signal)
    signal.signal(signal.SIGINT, forward_signal)
    signal.signal(signal.SIGHUP, forward_signal)

    while True:
        try:
            readable, _, _ = select.select([fd, stdin_fd], [], [])
        except InterruptedError:
            continue
        if fd in readable:
            try:
                output = os.read(fd, 65536)
            except OSError:
                output = b""
            if not output:
                break
            stdout.write(output)
            stdout.flush()
        if stdin_fd in readable:
            try:
                chunk = os.read(stdin_fd, 65536)
            except OSError:
                chunk = b""
            if not chunk:
                try:
                    os.kill(child_pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                break
            pending.extend(chunk)
            while len(pending) >= 5:
                frame_type = pending[0:1]
                length = struct.unpack(">I", pending[1:5])[0]
                if length > 4 * 1024 * 1024:
                    return 3
                if len(pending) < 5 + length:
                    break
                payload = bytes(pending[5:5 + length])
                del pending[:5 + length]
                if frame_type == b"I":
                    write_all(fd, payload)
                elif frame_type == b"R" and len(payload) >= 4:
                    new_cols, new_rows = struct.unpack(">HH", payload[:4])
                    new_cols = max(20, min(500, new_cols))
                    new_rows = max(5, min(300, new_rows))
                    set_window_size(fd, new_cols, new_rows)
                    try:
                        os.kill(child_pid, signal.SIGWINCH)
                    except ProcessLookupError:
                        pass

    try:
        _, status = os.waitpid(child_pid, 0)
    except ChildProcessError:
        status = 0
    if os.WIFEXITED(status):
        return os.WEXITSTATUS(status)
    if os.WIFSIGNALED(status):
        return 128 + os.WTERMSIG(status)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
