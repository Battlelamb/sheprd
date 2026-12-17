"""Teleport's optional ignored files. Run with python3 -IS on each host."""

import contextlib
import json
import os
import stat
import subprocess
import sys

DIRECTORY = os.O_DIRECTORY | os.O_NOFOLLOW
LIMIT = 64
FILE_LIMIT = 1024 * 1024
GIT = ["git", "-c", "core.fsmonitor=false"]


def require(condition):
    if not condition:
        raise ValueError()


def valid(path):
    return (
        path.isprintable()
        and len(path.encode()) <= 1024
        and all(part.casefold() not in ("", ".", "..", ".git") for part in path.split("/"))
        and path.casefold() != ".envrc"
        and path.split("/")[-1].casefold() not in (".gitignore", ".gitattributes")
        and not path.casefold().startswith(".herdr/teleport/")
    )


@contextlib.contextmanager
def parent(path, create=False):
    # Pin each directory before descending. A symlink in a checkout must
    # never redirect a read or a write to a file elsewhere on that host.
    require(valid(path))
    *parts, name = path.split("/")
    directory = os.open(".", DIRECTORY)
    try:
        for part in parts:
            if create:
                try:
                    os.mkdir(part, 0o700, dir_fd=directory)
                except FileExistsError:
                    pass
            child = os.open(part, DIRECTORY, dir_fd=directory)
            os.close(directory)
            directory = child
            try:
                os.stat(".git", dir_fd=directory, follow_symlinks=False)
            except FileNotFoundError:
                continue
            raise ValueError()  # nested repository
        yield directory, name
    finally:
        os.close(directory)


def entry(path, info):
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size <= FILE_LIMIT)
    return dict(path=path, size=info.st_size,
                stamp=[info.st_dev, info.st_ino, info.st_mtime_ns, info.st_ctime_ns])


def scan():
    files = []
    # --ignored=matching finds a single ignored file even under an
    # untracked directory, but does not descend into an ignored directory.
    # Disable renames so a second path cannot impersonate a status record.
    args = GIT + ["--no-optional-locks", "status", "--porcelain=v1", "--no-renames",
                  "--ignored=matching", "--untracked-files=normal", "-z"]
    with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as git:
        data = git.stdout.read(1024 * 1024 + 1)
        if len(data) > 1024 * 1024:
            git.kill()
            raise ValueError()
        require(git.wait() == 0)
    for raw in data.split(b"\0"):
        if not raw.startswith(b"!! ") or raw.endswith(b"/"):
            continue
        try:
            path = raw[3:].decode()
            with parent(path) as (directory, name):
                info = os.stat(name, dir_fd=directory, follow_symlinks=False)
                file = entry(path, info)
        except (ValueError, OSError):
            continue
        if len(files) == LIMIT:
            return dict(files=files, truncated=True)
        files.append(file)
    return dict(files=files, truncated=False)


def capture(files):
    # Read only the files the person selected, rechecking the exact
    # directory entry both before and after the bounded read.
    for file in files:
        path = file["path"]
        with parent(path) as (directory, name):
            flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
            with os.fdopen(os.open(name, flags, dir_fd=directory), "rb") as source:
                require(entry(path, os.fstat(source.fileno())) == file)
                data = source.read(file["size"] + 1)
                require(len(data) == file["size"])
                require(entry(path, os.fstat(source.fileno())) == file)
                sys.stdout.buffer.write(data)


def install(files):
    # Reserve every path exclusively before writing any bytes. Roll back
    # only entries we still own on conflict or a short transfer.
    with contextlib.ExitStack() as stack:
        targets = []
        try:
            for file in files:
                directory, name = stack.enter_context(parent(file["path"], True))
                flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
                fd = os.open(name, flags, 0o600, dir_fd=directory)
                stack.callback(os.close, fd)
                targets.append((directory, name, fd, file["size"]))
            for _, _, fd, size in targets:
                data = sys.stdin.buffer.read(size)
                require(len(data) == size and os.write(fd, data) == size)
            require(not sys.stdin.buffer.read(1))
        except BaseException:
            for directory, name, fd, _ in targets:
                with contextlib.suppress(OSError):
                    info = os.stat(name, dir_fd=directory, follow_symlinks=False)
                    if os.path.samestat(info, os.fstat(fd)):
                        os.unlink(name, dir_fd=directory)
            raise


def main(mode, checkout):
    os.umask(0o077)
    os.chdir(checkout)
    require(subprocess.check_output(GIT + ["rev-parse", "--show-prefix"]) == b"\n")
    if mode == "scan":
        print(json.dumps(scan()))
        return
    files = json.loads(sys.stdin.buffer.readline(512 * 1024))
    require(0 < len(files) <= LIMIT)
    require(all(0 <= f["size"] <= FILE_LIMIT and valid(f["path"]) for f in files))
    # A global ignore on one host need not exist on the other. Never
    # install a secret that Git there would offer to stage.
    paths = b"".join(f["path"].encode() + b"\0" for f in files)
    ignored = subprocess.check_output(
        GIT + ["check-ignore", "-z", "--stdin"], input=paths, stderr=subprocess.DEVNULL
    )
    require(ignored == paths)
    if mode == "capture":
        capture(files)
    elif mode == "install":
        install(files)


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except Exception:
        # Do not include file names or data in command diagnostics.
        sys.exit("Cannot copy ignored files. Check ignore rules, changed files and existing paths.")
