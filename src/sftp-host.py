import os
import pty
import re
import select
import signal
import sys
import time


PROMPT_PATTERN = rb"sftp>\s*$"


def read_until(fd, pattern, timeout=15.0):
    output = bytearray()
    deadline = time.time() + timeout
    regex = re.compile(pattern, re.IGNORECASE)
    closed = False
    while time.time() < deadline:
        if regex.search(bytes(output[-16384:])):
            return bytes(output), True, False
        ready, _, _ = select.select([fd], [], [], 0.2)
        if ready:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                closed = True
                break
            if not chunk:
                closed = True
                break
            output.extend(chunk)
    return bytes(output), bool(regex.search(bytes(output[-16384:]))), closed


def terminate_child(pid, sig=signal.SIGTERM):
    try:
        os.kill(pid, sig)
    except Exception:
        pass
    try:
        os.waitpid(pid, 0)
    except Exception:
        pass


def emit(fd, data, secret):
    if secret:
        data = data.replace(secret, b"[REDACTED]")
    if data:
        os.write(fd, data)


def wait_for_exit(pid, fd, secret, timeout=20.0):
    output = bytearray()
    deadline = time.time() + timeout
    status = None
    while time.time() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.2)
        if ready:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                chunk = b""
            if chunk:
                output.extend(chunk)
                continue
        try:
            waited, status = os.waitpid(pid, os.WNOHANG)
        except ChildProcessError:
            waited = pid
            status = 0
        if waited:
            break
    emit(sys.stdout.buffer.fileno(), bytes(output), secret)
    if status is None:
        terminate_child(pid, signal.SIGKILL)
        return 1, bytes(output)
    if os.WIFEXITED(status):
        return os.WEXITSTATUS(status), bytes(output)
    if os.WIFSIGNALED(status):
        return 128 + os.WTERMSIG(status), bytes(output)
    return 1, bytes(output)


def main():
    if len(sys.argv) < 5:
        return 2
    password_file = sys.argv[1]
    command_file = sys.argv[2]
    password = ""
    try:
        with open(password_file, "r", encoding="utf-8") as handle:
            password = handle.read()
    except OSError:
        pass
    command_text = ""
    try:
        with open(command_file, "r", encoding="utf-8") as handle:
            command_text = handle.read()
    except OSError:
        return 2
    command = sys.argv[3:]
    secret = password.encode("utf-8")
    stdout_fd = sys.stdout.buffer.fileno()
    pid, fd = pty.fork()
    if pid == 0:
        try:
            os.environ["SSH_ASKPASS_REQUIRE"] = "never"
            os.execvp(command[0], command)
        except Exception as error:
            os.write(2, ("sftp-host exec failed: %s\n" % error).encode("utf-8", "replace"))
            os._exit(127)

    output, got_prompt, closed = read_until(
        fd,
        rb"(?:password|passphrase).*?:|sftp>\s*$",
        timeout=20.0
    )
    emit(stdout_fd, output, secret)
    if not got_prompt:
        terminate_child(pid)
        return 1
    if re.search(rb"(?:password|passphrase).*?:", output, re.IGNORECASE):
        if not password:
            return 1
        os.write(fd, password.encode("utf-8") + b"\n")
        output, got_sftp, closed = read_until(fd, PROMPT_PATTERN, timeout=20.0)
        emit(stdout_fd, output, secret)
        if not got_sftp:
            terminate_child(pid)
            return 1

    commands = [
        line.strip()
        for line in command_text.splitlines()
        if line.strip() and line.strip().lower() != "quit"
    ]
    for line in commands:
        os.write(fd, line.encode("utf-8") + b"\n")
        output, got_sftp, closed = read_until(fd, PROMPT_PATTERN, timeout=30.0)
        emit(stdout_fd, output, secret)
        if closed or not got_sftp:
            try:
                os.kill(pid, signal.SIGTERM)
            except Exception:
                pass
            return 1

    os.write(fd, b"quit\n")
    exit_code, output = wait_for_exit(pid, fd, secret)
    lowered = output.lower()
    if exit_code == 0 and (b"connection closed" in lowered or b"permission denied" in lowered):
        return 1
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
