"""Regression checks for the observer. No files or media are required."""
import unittest
from check_writes import inspect


class ClassifierTests(unittest.TestCase):
    def test_volatile(self):
        for record in (
            b'12345 write(1<pipe:[4107]>, ""..., 5) = 5',
            b'3 writev(8<socket:[123]>, [{iov_base=""..., iov_len=17}], 1) = 17',
            b'openat(AT_FDCWD</>, "/lib/libm.so", O_RDONLY|O_CLOEXEC) = 3</lib/libm.so>',
            b'openat(AT_FDCWD</>, "/dev/null", O_WRONLY) = 4</dev/null>',
            b'mmap(NULL, 4096, PROT_READ|PROT_WRITE, MAP_PRIVATE, 3</lib/libm.so>, 0) = 0x12345',
        ):
            self.assertIsNone(inspect(record))

    def test_rejects_unknown_and_possible_persistence(self):
        for record in (
            b'write(4, ""..., 256) = 256',
            b'write(1</file>, ""..., 7) = 7',
            b'4 pwrite64(3</file>, ""..., 1, 2) = 1',
            b'openat(AT_FDCWD</>, "/file", O_WRONLY|O_CREAT, 0600) = 7</file>',
            b'open("/file", O_RDWR) = 6</file>',
            b'mmap(NULL, 4096, PROT_READ|PROT_WRITE, MAP_SHARED, 3</file>, 0) = 0x12345',
            b'io_uring_setup(32, {}) = 3<anon_inode:[io_uring]>',
            b'write(2<pipe:[123]>, <unfinished ...>',
            b'unknown',
        ):
            self.assertIsNotNone(inspect(record))


if __name__ == "__main__":
    unittest.main()
