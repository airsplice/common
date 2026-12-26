# airsplice-memory

Keeps an Airsplice app from holding several times the memory it is using.
The apps take and free large blocks all the time (pictures, and a show
each time it is copied or saved), on threads that come and go, and the
system's allocator would keep what they free.

| Function | When | What |
|---|---|---|
| `return_large_blocks()` | First thing in `main`, before any other thread allocates | Has glibc give large blocks back as soon as they are freed. Leaves `MALLOC_MMAP_THRESHOLD_` alone if it is set |
| `give_back_memory()` | After a big piece of work on a background thread, such as a save | Hands freed memory back: `malloc_trim` on Linux with glibc, `malloc_zone_pressure_relief` on macOS |

Both do nothing where they do not apply, so they are called without
`cfg`. No dependencies.
