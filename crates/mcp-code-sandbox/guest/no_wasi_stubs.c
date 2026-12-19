/*
 * Zero-WASI deterministic stubs for QuickJS-NG compiled with wasi-sdk.
 *
 * Linked BEFORE libc so wasm-ld resolves WASI syscalls locally and emits
 * ZERO `wasi_snapshot_preview1` imports in `quickjs_guest.wasm`.
 * The host verifies `module.imports()` at startup and fails closed if any
 * WASI import ever slips into the binary.
 */

#include <stdint.h>
#include <stddef.h>
#include <wasi/api.h>

/* Deterministic monotonic clock (zero wall-clock side channel). */
static uint64_t g_mono_ns = 1700000000000000000ULL;

__wasi_errno_t __wasi_clock_time_get(
    __wasi_clockid_t id,
    __wasi_timestamp_t precision,
    __wasi_timestamp_t *time
) {
    (void)id;
    (void)precision;
    if (time) {
        g_mono_ns += 1000ULL;
        *time = g_mono_ns;
    }
    return __WASI_ERRNO_SUCCESS;
}

__wasi_errno_t __wasi_clock_res_get(
    __wasi_clockid_t id,
    __wasi_timestamp_t *resolution
) {
    (void)id;
    if (resolution) {
        *resolution = 1000ULL;
    }
    return __WASI_ERRNO_SUCCESS;
}

/* Deterministic PRNG for Math.random() / libc arc4random (zero host entropy). */
static uint64_t g_prng_state = 0x9e3779b97f4a7c15ULL;

static uint64_t next_u64(void) {
    uint64_t x = g_prng_state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    g_prng_state = x;
    return x * 2685821657736338717ULL;
}

__wasi_errno_t __wasi_random_get(uint8_t *buf, __wasi_size_t buf_len) {
    if (!buf) {
        return __WASI_ERRNO_INVAL;
    }
    __wasi_size_t i = 0;
    while (i < buf_len) {
        uint64_t r = next_u64();
        for (int b = 0; b < 8 && i < buf_len; b++, i++) {
            buf[i] = (uint8_t)((r >> (b * 8)) & 0xffU);
        }
    }
    return __WASI_ERRNO_SUCCESS;
}

/* No filesystem, stdio, env, or argv access. */
__wasi_errno_t __wasi_fd_write(
    __wasi_fd_t fd,
    const __wasi_ciovec_t *iovs,
    size_t iovs_len,
    __wasi_size_t *nwritten
) {
    (void)fd;
    (void)iovs;
    (void)iovs_len;
    if (nwritten) {
        *nwritten = 0;
    }
    return __WASI_ERRNO_NOSYS;
}

__wasi_errno_t __wasi_fd_read(
    __wasi_fd_t fd,
    const __wasi_iovec_t *iovs,
    size_t iovs_len,
    __wasi_size_t *nread
) {
    (void)fd;
    (void)iovs;
    (void)iovs_len;
    if (nread) {
        *nread = 0;
    }
    return __WASI_ERRNO_NOSYS;
}

__wasi_errno_t __wasi_fd_close(__wasi_fd_t fd) {
    (void)fd;
    return __WASI_ERRNO_NOSYS;
}

__wasi_errno_t __wasi_fd_seek(
    __wasi_fd_t fd,
    __wasi_filedelta_t offset,
    __wasi_whence_t whence,
    __wasi_filesize_t *newoffset
) {
    (void)fd;
    (void)offset;
    (void)whence;
    if (newoffset) {
        *newoffset = 0;
    }
    return __WASI_ERRNO_NOSYS;
}

__wasi_errno_t __wasi_fd_fdstat_get(__wasi_fd_t fd, __wasi_fdstat_t *stat) {
    (void)fd;
    (void)stat;
    return __WASI_ERRNO_BADF;
}

__wasi_errno_t __wasi_fd_prestat_get(__wasi_fd_t fd, __wasi_prestat_t *buf) {
    (void)fd;
    (void)buf;
    return __WASI_ERRNO_BADF;
}

__wasi_errno_t __wasi_fd_prestat_dir_name(
    __wasi_fd_t fd,
    uint8_t *path,
    __wasi_size_t path_len
) {
    (void)fd;
    (void)path;
    (void)path_len;
    return __WASI_ERRNO_BADF;
}

__wasi_errno_t __wasi_environ_sizes_get(
    __wasi_size_t *environc,
    __wasi_size_t *environ_buf_size
) {
    if (environc) *environc = 0;
    if (environ_buf_size) *environ_buf_size = 0;
    return __WASI_ERRNO_SUCCESS;
}

__wasi_errno_t __wasi_environ_get(uint8_t **environ, uint8_t *environ_buf) {
    (void)environ;
    (void)environ_buf;
    return __WASI_ERRNO_SUCCESS;
}

__wasi_errno_t __wasi_args_sizes_get(
    __wasi_size_t *argc,
    __wasi_size_t *argv_buf_size
) {
    if (argc) *argc = 0;
    if (argv_buf_size) *argv_buf_size = 0;
    return __WASI_ERRNO_SUCCESS;
}

__wasi_errno_t __wasi_args_get(uint8_t **argv, uint8_t *argv_buf) {
    (void)argv;
    (void)argv_buf;
    return __WASI_ERRNO_SUCCESS;
}

__wasi_errno_t __wasi_sched_yield(void) {
    return __WASI_ERRNO_SUCCESS;
}

__wasi_errno_t __wasi_poll_oneoff(
    const __wasi_subscription_t *in,
    __wasi_event_t *out,
    __wasi_size_t nsubscriptions,
    __wasi_size_t *nevents
) {
    (void)in;
    (void)out;
    (void)nsubscriptions;
    if (nevents) *nevents = 0;
    return __WASI_ERRNO_NOSYS;
}

_Noreturn void __wasi_proc_exit(__wasi_exitcode_t rval) {
    (void)rval;
    __builtin_trap();
}

/*
 * P3-H1: Override musl's bulk-memory `memcpy`/`memmove`/`memset` with explicit
 * fuel-metered loops compiled with `-mno-bulk-memory` so `new Uint8Array(8e6).fill(i)`
 * consumes O(N) Wasmtime fuel instead of 1 fuel per 8 MiB `memory.fill`/`memory.copy`.
 */
void *memset(void *dst, int c, size_t n) {
    volatile uint8_t *p = (volatile uint8_t *)dst;
    uint8_t byte = (uint8_t)c;
    for (size_t i = 0; i < n; i++) {
        p[i] = byte;
    }
    return dst;
}

void *memcpy(void *restrict dst, const void *restrict src, size_t n) {
    volatile uint8_t *d = (volatile uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    for (size_t i = 0; i < n; i++) {
        d[i] = s[i];
    }
    return dst;
}

void *memmove(void *dst, const void *src, size_t n) {
    volatile uint8_t *d = (volatile uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    if ((uintptr_t)d < (uintptr_t)s) {
        for (size_t i = 0; i < n; i++) {
            d[i] = s[i];
        }
    } else if ((uintptr_t)d > (uintptr_t)s) {
        for (size_t i = n; i > 0; i--) {
            d[i - 1] = s[i - 1];
        }
    }
    return dst;
}

extern void *malloc(size_t size);

void *calloc(size_t nmemb, size_t size) {
    if (nmemb != 0 && size > (SIZE_MAX / nmemb)) {
        return NULL;
    }
    size_t total = nmemb * size;
    void *p = malloc(total);
    if (p) {
        memset(p, 0, total);
    }
    return p;
}
