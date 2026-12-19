/*
 * Zero-WASI QuickJS-NG guest bridge for `mcp-code-sandbox`.
 *
 * Host imports (ONLY these two `env` functions; zero WASI):
 *   - env.host_start_call(req_ptr, req_len) -> i64
 *       Submits a JSON tool call request `{"name": "...", "args": ...}` to the
 *       host WS bridge. Returns call_id (> 0) on success, or negative error code:
 *         -1: max_tool_calls_exceeded
 *         -2: recursive_execute_code_blocked
 *         -3: tool_not_available
 *         -4: invalid_tool_request
 *         -5: host_disconnected
 *   - env.host_wait_result(buf_ptr, buf_cap) -> i32
 *       Waits for the next `tool_result` JSON frame from the host WS bridge:
 *         `{"id": <u64>, "ok": bool, "result": <any>, "error": <str|null>}`
 *       Returns byte length written into `buf_ptr` (> 0), or negative error code.
 *
 * Guest exports:
 *   - memory
 *   - guest_alloc(len) -> ptr
 *   - guest_free(ptr)
 *   - guest_run(script_ptr, script_len, config_ptr, config_len) -> u64
 *       Returns packed `(out_ptr << 32) | out_len` pointing to a UTF-8 JSON
 *       result envelope allocated via malloc (freed when the Wasmtime Store drops).
 */

#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

#include "quickjs.h"

__attribute__((import_module("env"), import_name("host_start_call")))
extern int64_t host_start_call(uint32_t req_ptr, uint32_t req_len);

__attribute__((import_module("env"), import_name("host_wait_result")))
extern int32_t host_wait_result(uint32_t buf_ptr, uint32_t buf_cap);

#define MAX_PENDING_CALLS 64
#define MAX_ALLOC_BYTES (256U * 1024U)
#define MAX_TOOL_REQ_BYTES (64U * 1024U)
#define TOOL_RESULT_BUF_BYTES (128U * 1024U)
#define HARD_MAX_RETURN_BYTES (64U * 1024U)
#define HARD_MAX_SCRIPT_BYTES (16U * 1024U)
#define HARD_MAX_QJS_STACK_BYTES (256U * 1024U)

typedef struct {
    int in_use;
    int64_t call_id;
    JSValue resolve;
    JSValue reject;
} PendingCall;

typedef struct {
    PendingCall pending[MAX_PENDING_CALLS];
    size_t pending_count;
    uint32_t max_tool_calls;
    uint32_t tool_calls_started;
    size_t qjs_mem_limit;
    int serializing_call;
    int teardown;
} BridgeState;

static BridgeState g_state;
static uint8_t g_result_buf[TOOL_RESULT_BUF_BYTES];

static uint64_t pack_slice(const char *ptr, size_t len) {
    return (((uint64_t)(uintptr_t)ptr) << 32) | ((uint64_t)(uint32_t)len);
}

/* Truncate `s` to at most `max_bytes` without slicing inside a multi-byte UTF-8 sequence (P3-M3). */
static size_t utf8_safe_prefix_len(const char *s, size_t max_bytes) {
    size_t len = strlen(s);
    if (len <= max_bytes) {
        return len;
    }
    size_t n = max_bytes;
    while (n > 0 && (((unsigned char)s[n]) & 0xC0U) == 0x80U) {
        n--;
    }
    return n;
}

/* JSON-escape `s` into a newly allocated NUL-terminated buffer. */
static char *build_error_json(const char *code, const char *message) {
    if (!code) code = "internal_error";
    if (!message) message = "sandbox error";
    size_t msg_len = utf8_safe_prefix_len(message, 512);
    size_t cap = strlen(code) + msg_len * 6 + 128;
    char *out = (char *)malloc(cap);
    if (!out) return NULL;
    size_t pos = 0;
    pos += (size_t)snprintf(out + pos, cap - pos, "{\"ok\":false,\"error\":\"%s\",\"message\":\"", code);
    for (size_t i = 0; i < msg_len && pos + 8 < cap; i++) {
        unsigned char c = (unsigned char)message[i];
        if (c == '"' || c == '\\') {
            out[pos++] = '\\';
            out[pos++] = (char)c;
        } else if (c == '\n') {
            out[pos++] = '\\';
            out[pos++] = 'n';
        } else if (c == '\r') {
            out[pos++] = '\\';
            out[pos++] = 'r';
        } else if (c == '\t') {
            out[pos++] = '\\';
            out[pos++] = 't';
        } else if (c < 0x20) {
            pos += (size_t)snprintf(out + pos, cap - pos, "\\u%04x", (unsigned)c);
        } else {
            out[pos++] = (char)c;
        }
    }
    pos += (size_t)snprintf(out + pos, cap - pos, "\"}");
    return out;
}

static char *build_ok_json(const char *value_json, size_t value_len) {
    size_t cap = value_len + 32;
    char *out = (char *)malloc(cap);
    if (!out) return NULL;
    memcpy(out, "{\"ok\":true,\"value\":", 19);
    memcpy(out + 19, value_json, value_len);
    out[19 + value_len] = '}';
    out[20 + value_len] = '\0';
    return out;
}

static JSValue make_rejected_promise(JSContext *ctx, const char *msg) {
    JSValue resolving[2];
    JSValue promise = JS_NewPromiseCapability(ctx, resolving);
    if (JS_IsException(promise)) {
        return promise;
    }
    JSValue err = JS_NewError(ctx);
    if (JS_IsException(err)) {
        JS_FreeValue(ctx, resolving[0]);
        JS_FreeValue(ctx, resolving[1]);
        JS_FreeValue(ctx, promise);
        return JS_EXCEPTION;
    }
    JSValue msg_str = JS_NewString(ctx, msg);
    if (JS_IsException(msg_str)) {
        JS_FreeValue(ctx, err);
        JS_FreeValue(ctx, resolving[0]);
        JS_FreeValue(ctx, resolving[1]);
        JS_FreeValue(ctx, promise);
        return JS_EXCEPTION;
    }
    if (JS_DefinePropertyValueStr(ctx, err, "message", msg_str, JS_PROP_C_W_E) < 0) {
        JS_FreeValue(ctx, err);
        JS_FreeValue(ctx, resolving[0]);
        JS_FreeValue(ctx, resolving[1]);
        JS_FreeValue(ctx, promise);
        return JS_EXCEPTION;
    }
    JSValue ret = JS_Call(ctx, resolving[1], JS_UNDEFINED, 1, &err);
    int call_failed = JS_IsException(ret);
    JS_FreeValue(ctx, ret);
    JS_FreeValue(ctx, err);
    JS_FreeValue(ctx, resolving[0]);
    JS_FreeValue(ctx, resolving[1]);
    if (call_failed) {
        JS_FreeValue(ctx, promise);
        return JS_EXCEPTION;
    }
    return promise;
}

static JSValue js_console_noop(
    JSContext *ctx,
    JSValueConst this_val,
    int argc,
    JSValueConst *argv
) {
    (void)ctx;
    (void)this_val;
    (void)argc;
    (void)argv;
    return JS_UNDEFINED;
}

static JSValue js_swarm_call(
    JSContext *ctx,
    JSValueConst this_val,
    int argc,
    JSValueConst *argv
) {
    (void)this_val;
    /* P3-M3: Block tool calls during error teardown. */
    if (g_state.teardown) {
        return make_rejected_promise(ctx, "sandbox_teardown: swarm.call is disabled during teardown");
    }
    /* P3-H3: Reject re-entrant swarm.call from user args.toJSON() / Proxy getters. */
    if (g_state.serializing_call) {
        return make_rejected_promise(ctx, "reentrant_tool_call_blocked: swarm.call cannot be called re-entrantly during argument serialization");
    }
    if (argc < 1 || !JS_IsString(argv[0])) {
        return make_rejected_promise(ctx, "invalid_tool_request: swarm.call(name, args) requires a string tool name");
    }

    size_t name_len = 0;
    const char *name = JS_ToCStringLen(ctx, &name_len, argv[0]);
    if (!name) {
        return JS_EXCEPTION;
    }
    if (name_len == 0 || name_len > 128) {
        JS_FreeCString(ctx, name);
        return make_rejected_promise(ctx, "invalid_tool_request: tool name must be 1..=128 bytes");
    }
    /* Sandbox-side defense-in-depth against recursive execute_code. */
    if (strcmp(name, "execute_code") == 0) {
        JS_FreeCString(ctx, name);
        return make_rejected_promise(ctx, "recursive_execute_code_blocked: execute_code cannot be called recursively");
    }
    if (g_state.tool_calls_started >= g_state.max_tool_calls) {
        JS_FreeCString(ctx, name);
        return make_rejected_promise(ctx, "max_tool_calls_exceeded: tool call budget exhausted");
    }

    /* P3-H3 + P3-M1: Serialize using a null-prototype object + DefinePropertyValueStr so
     * Object.prototype setters/getters never intercept `name`/`args`, and guard re-entrancy. */
    JSValue args_val = (argc >= 2 && !JS_IsUndefined(argv[1]))
        ? JS_DupValue(ctx, argv[1])
        : JS_NewObjectProto(ctx, JS_NULL);
    if (JS_IsException(args_val)) {
        JS_FreeCString(ctx, name);
        return JS_EXCEPTION;
    }
    JSValue req_obj = JS_NewObjectProto(ctx, JS_NULL);
    if (JS_IsException(req_obj)) {
        JS_FreeValue(ctx, args_val);
        JS_FreeCString(ctx, name);
        return JS_EXCEPTION;
    }
    JSValue name_val = JS_NewStringLen(ctx, name, name_len);
    JS_FreeCString(ctx, name);
    if (JS_IsException(name_val)) {
        JS_FreeValue(ctx, args_val);
        JS_FreeValue(ctx, req_obj);
        return JS_EXCEPTION;
    }
    if (JS_DefinePropertyValueStr(ctx, req_obj, "name", name_val, JS_PROP_C_W_E) < 0) {
        JS_FreeValue(ctx, args_val);
        JS_FreeValue(ctx, req_obj);
        return JS_EXCEPTION;
    }
    if (JS_DefinePropertyValueStr(ctx, req_obj, "args", args_val, JS_PROP_C_W_E) < 0) {
        JS_FreeValue(ctx, req_obj);
        return JS_EXCEPTION;
    }

    g_state.serializing_call = 1;
    JSValue req_json_val = JS_JSONStringify(ctx, req_obj, JS_UNDEFINED, JS_UNDEFINED);
    g_state.serializing_call = 0;
    JS_FreeValue(ctx, req_obj);
    if (JS_IsException(req_json_val)) {
        return req_json_val;
    }
    if (!JS_IsString(req_json_val)) {
        JS_FreeValue(ctx, req_json_val);
        return make_rejected_promise(ctx, "invalid_tool_request: tool arguments must be JSON-serializable");
    }

    size_t req_len = 0;
    const char *req_str = JS_ToCStringLen(ctx, &req_len, req_json_val);
    if (!req_str) {
        JS_FreeValue(ctx, req_json_val);
        return JS_EXCEPTION;
    }
    if (req_len > MAX_TOOL_REQ_BYTES) {
        JS_FreeCString(ctx, req_str);
        JS_FreeValue(ctx, req_json_val);
        return make_rejected_promise(ctx, "invalid_tool_request: serialized tool args exceed 64 KiB");
    }

    /* P3-H3: Reserve free slot strictly AFTER JSON serialization (no re-entrant clobber). */
    int slot = -1;
    for (int i = 0; i < MAX_PENDING_CALLS; i++) {
        if (!g_state.pending[i].in_use) {
            slot = i;
            break;
        }
    }
    if (slot < 0) {
        JS_FreeCString(ctx, req_str);
        JS_FreeValue(ctx, req_json_val);
        return make_rejected_promise(ctx, "max_pending_calls_exceeded: too many pending tool calls");
    }

    int64_t call_id = host_start_call((uint32_t)(uintptr_t)req_str, (uint32_t)req_len);
    JS_FreeCString(ctx, req_str);
    JS_FreeValue(ctx, req_json_val);

    if (call_id <= 0) {
        const char *msg = "tool_call_rejected";
        if (call_id == -1) msg = "max_tool_calls_exceeded: tool call budget exhausted";
        else if (call_id == -2) msg = "recursive_execute_code_blocked: execute_code cannot be called recursively";
        else if (call_id == -3) msg = "tool_not_available: requested tool is not in available_tools";
        else if (call_id == -4) msg = "invalid_tool_request: malformed tool call payload";
        else if (call_id == -5) msg = "host_disconnected: WebSocket bridge closed";
        return make_rejected_promise(ctx, msg);
    }

    JSValue resolving[2];
    JSValue promise = JS_NewPromiseCapability(ctx, resolving);
    if (JS_IsException(promise)) {
        return promise;
    }

    g_state.pending[slot].in_use = 1;
    g_state.pending[slot].call_id = call_id;
    g_state.pending[slot].resolve = resolving[0];
    g_state.pending[slot].reject = resolving[1];
    g_state.pending_count++;
    g_state.tool_calls_started++;
    return promise;
}

/*
 * P3-M1 & P3-M2: Detach prototype on parsed tool_result (blocking Object.prototype getters),
 * check JS_IsException on every QuickJS API call, and return -1 on parse/OOM failure so the
 * main event loop aborts immediately with `memory_limit_exceeded` instead of hanging 15s.
 */
static int settle_pending_from_json(JSContext *ctx, const char *buf, size_t len) {
    JSValue msg = JS_ParseJSON(ctx, buf, len, "<tool_result>");
    if (JS_IsException(msg)) {
        JSValue exc = JS_GetException(ctx);
        JS_FreeValue(ctx, exc);
        return -1;
    }
    if (!JS_IsObject(msg)) {
        JS_FreeValue(ctx, msg);
        return -1;
    }
    /* Detach Object.prototype so hostile getters (`Object.prototype.result`) can never fire. */
    if (JS_SetPrototype(ctx, msg, JS_NULL) < 0) {
        JSValue exc = JS_GetException(ctx);
        JS_FreeValue(ctx, exc);
        JS_FreeValue(ctx, msg);
        return -1;
    }

    JSValue id_val = JS_GetPropertyStr(ctx, msg, "id");
    if (JS_IsException(id_val)) {
        JSValue exc = JS_GetException(ctx);
        JS_FreeValue(ctx, exc);
        JS_FreeValue(ctx, msg);
        return -1;
    }
    int64_t call_id = 0;
    if (JS_ToInt64(ctx, &call_id, id_val) != 0) {
        JSValue exc = JS_GetException(ctx);
        JS_FreeValue(ctx, exc);
        JS_FreeValue(ctx, id_val);
        JS_FreeValue(ctx, msg);
        return -1;
    }
    JS_FreeValue(ctx, id_val);

    int slot = -1;
    for (int i = 0; i < MAX_PENDING_CALLS; i++) {
        if (g_state.pending[i].in_use && g_state.pending[i].call_id == call_id) {
            slot = i;
            break;
        }
    }
    if (slot < 0) {
        JS_FreeValue(ctx, msg);
        return 0;
    }

    JSValue ok_val = JS_GetPropertyStr(ctx, msg, "ok");
    if (JS_IsException(ok_val)) {
        JSValue exc = JS_GetException(ctx);
        JS_FreeValue(ctx, exc);
        JS_FreeValue(ctx, msg);
        return -1;
    }
    int is_ok = JS_ToBool(ctx, ok_val);
    JS_FreeValue(ctx, ok_val);
    if (is_ok < 0) {
        JSValue exc = JS_GetException(ctx);
        JS_FreeValue(ctx, exc);
        JS_FreeValue(ctx, msg);
        return -1;
    }

    JSValue resolve_fn = g_state.pending[slot].resolve;
    JSValue reject_fn = g_state.pending[slot].reject;
    g_state.pending[slot].in_use = 0;
    g_state.pending[slot].call_id = 0;
    g_state.pending[slot].resolve = JS_UNDEFINED;
    g_state.pending[slot].reject = JS_UNDEFINED;
    if (g_state.pending_count > 0) {
        g_state.pending_count--;
    }

    int rc = 0;
    if (is_ok > 0) {
        JSValue res_val = JS_GetPropertyStr(ctx, msg, "result");
        if (JS_IsException(res_val)) {
            JSValue exc = JS_GetException(ctx);
            JS_FreeValue(ctx, exc);
            rc = -1;
        } else {
            JSValue call_ret = JS_Call(ctx, resolve_fn, JS_UNDEFINED, 1, &res_val);
            if (JS_IsException(call_ret)) {
                JSValue exc = JS_GetException(ctx);
                JS_FreeValue(ctx, exc);
                rc = -1;
            }
            JS_FreeValue(ctx, call_ret);
            JS_FreeValue(ctx, res_val);
        }
    } else {
        JSValue err_str_val = JS_GetPropertyStr(ctx, msg, "error");
        const char *err_cstr = NULL;
        if (!JS_IsException(err_str_val) && JS_IsString(err_str_val)) {
            err_cstr = JS_ToCString(ctx, err_str_val);
        } else if (JS_IsException(err_str_val)) {
            JSValue exc = JS_GetException(ctx);
            JS_FreeValue(ctx, exc);
        }
        JSValue err_obj = JS_NewError(ctx);
        if (JS_IsException(err_obj)) {
            JSValue exc = JS_GetException(ctx);
            JS_FreeValue(ctx, exc);
            rc = -1;
        } else {
            JSValue msg_val = JS_NewString(ctx, err_cstr ? err_cstr : "tool execution failed");
            if (JS_IsException(msg_val)) {
                JSValue exc = JS_GetException(ctx);
                JS_FreeValue(ctx, exc);
                rc = -1;
            } else if (JS_DefinePropertyValueStr(ctx, err_obj, "message", msg_val, JS_PROP_C_W_E) < 0) {
                JSValue exc = JS_GetException(ctx);
                JS_FreeValue(ctx, exc);
                rc = -1;
            } else {
                JSValue call_ret = JS_Call(ctx, reject_fn, JS_UNDEFINED, 1, &err_obj);
                if (JS_IsException(call_ret)) {
                    JSValue exc = JS_GetException(ctx);
                    JS_FreeValue(ctx, exc);
                    rc = -1;
                }
                JS_FreeValue(ctx, call_ret);
            }
            JS_FreeValue(ctx, err_obj);
        }
        if (err_cstr) JS_FreeCString(ctx, err_cstr);
        JS_FreeValue(ctx, err_str_val);
    }

    JS_FreeValue(ctx, resolve_fn);
    JS_FreeValue(ctx, reject_fn);
    JS_FreeValue(ctx, msg);
    return rc;
}

/*
 * P3-M3: Hardened exception classifier.
 * - Latches `g_state.teardown = 1` so no JS hook can invoke `swarm.call`.
 * - Adds strictly bounded (+256 KiB, capped at 12 MiB) diagnostic headroom (NEVER unlimited).
 * - Never invokes arbitrary user `toString()` / `valueOf()` on plain objects (`Object.create(null)`).
 * - Classifies `memory_limit_exceeded` ONLY on QuickJS OOM sentinel (`JS_IsNull`) or genuine
 *   `Error` instances (`JS_IsError`), preventing string-throw error-code spoofing.
 */
static void classify_js_error(
    JSContext *ctx,
    JSValueConst err_val,
    const char **out_code,
    char *msg_buf,
    size_t msg_cap
) {
    g_state.teardown = 1;
    *out_code = "script_error";
    msg_buf[0] = '\0';

    /* QuickJS uses JS_NULL as its uncatchable out-of-memory exception sentinel. */
    if (JS_IsNull(err_val)) {
        *out_code = "memory_limit_exceeded";
        snprintf(msg_buf, msg_cap, "out of memory");
        return;
    }

    JSRuntime *rt = JS_GetRuntime(ctx);
    size_t diag_limit = g_state.qjs_mem_limit + (256U * 1024U);
    if (diag_limit > (12U * 1024U * 1024U)) {
        diag_limit = 12U * 1024U * 1024U;
    }
    JS_SetMemoryLimit(rt, diag_limit);

    if (JS_IsError(err_val)) {
        JSValue name_val = JS_GetPropertyStr(ctx, err_val, "name");
        JSValue msg_val = JS_GetPropertyStr(ctx, err_val, "message");
        const char *name_cstr = (!JS_IsException(name_val) && JS_IsString(name_val))
            ? JS_ToCString(ctx, name_val)
            : NULL;
        const char *msg_cstr = (!JS_IsException(msg_val) && JS_IsString(msg_val))
            ? JS_ToCString(ctx, msg_val)
            : NULL;
        if (JS_IsException(name_val)) {
            JSValue exc = JS_GetException(ctx);
            JS_FreeValue(ctx, exc);
        }
        if (JS_IsException(msg_val)) {
            JSValue exc = JS_GetException(ctx);
            JS_FreeValue(ctx, exc);
        }

        if (name_cstr && msg_cstr && msg_cstr[0] != '\0') {
            snprintf(msg_buf, msg_cap, "%s: %s", name_cstr, msg_cstr);
        } else if (msg_cstr && msg_cstr[0] != '\0') {
            snprintf(msg_buf, msg_cap, "%s", msg_cstr);
        } else if (name_cstr && name_cstr[0] != '\0') {
            snprintf(msg_buf, msg_cap, "%s", name_cstr);
        } else {
            snprintf(msg_buf, msg_cap, "script error");
        }

        if (name_cstr && strcmp(name_cstr, "InternalError") == 0 && msg_cstr) {
            if (strstr(msg_cstr, "out of memory") != NULL ||
                strstr(msg_cstr, "string too long") != NULL) {
                *out_code = "memory_limit_exceeded";
            } else if (strstr(msg_cstr, "stack overflow") != NULL ||
                       strstr(msg_cstr, "Maximum call stack") != NULL) {
                *out_code = "stack_overflow";
            }
        } else if (name_cstr && strcmp(name_cstr, "RangeError") == 0 && msg_cstr) {
            if (strstr(msg_cstr, "string too long") != NULL ||
                strstr(msg_cstr, "out of memory") != NULL ||
                strstr(msg_cstr, "allocation failed") != NULL ||
                strstr(msg_cstr, "invalid array length") != NULL) {
                *out_code = "memory_limit_exceeded";
            } else if (strstr(msg_cstr, "stack") != NULL) {
                *out_code = "stack_overflow";
            }
        } else if (name_cstr && strcmp(name_cstr, "SyntaxError") == 0) {
            *out_code = "syntax_error";
        }

        if (name_cstr) JS_FreeCString(ctx, name_cstr);
        if (msg_cstr) JS_FreeCString(ctx, msg_cstr);
        JS_FreeValue(ctx, name_val);
        JS_FreeValue(ctx, msg_val);
        return;
    }

    if (JS_IsString(err_val)) {
        const char *s = JS_ToCString(ctx, err_val);
        if (s) {
            snprintf(msg_buf, msg_cap, "%s", s);
            JS_FreeCString(ctx, s);
        } else {
            snprintf(msg_buf, msg_cap, "script threw string error");
        }
        return;
    }

    /* Non-Error primitive or user object: NEVER invoke user `.toString()` during teardown. */
    if (JS_IsNumber(err_val) || JS_IsBool(err_val) || JS_IsUndefined(err_val)) {
        const char *s = JS_ToCString(ctx, err_val);
        if (s) {
            snprintf(msg_buf, msg_cap, "%s", s);
            JS_FreeCString(ctx, s);
        } else {
            snprintf(msg_buf, msg_cap, "script threw non-Error value");
        }
    } else {
        snprintf(msg_buf, msg_cap, "unhandled non-Error exception");
    }
}

__attribute__((export_name("guest_alloc")))
uint32_t guest_alloc(uint32_t len) {
    if (len == 0 || len > MAX_ALLOC_BYTES) {
        return 0;
    }
    void *p = malloc((size_t)len);
    return (uint32_t)(uintptr_t)p;
}

__attribute__((export_name("guest_free")))
void guest_free(uint32_t ptr) {
    if (ptr != 0) {
        free((void *)(uintptr_t)ptr);
    }
}

__attribute__((export_name("guest_run")))
uint64_t guest_run(
    uint32_t script_ptr,
    uint32_t script_len,
    uint32_t config_ptr,
    uint32_t config_len
) {
    if (script_ptr == 0 || script_len == 0 || script_len > HARD_MAX_SCRIPT_BYTES) {
        char *err = build_error_json("script_too_large", "script must be 1..=16384 bytes");
        return err ? pack_slice(err, strlen(err)) : 0;
    }
    if (config_ptr == 0 || config_len == 0 || config_len > MAX_ALLOC_BYTES) {
        char *err = build_error_json("config_parse_error", "missing or invalid host config buffer");
        return err ? pack_slice(err, strlen(err)) : 0;
    }

    memset(&g_state, 0, sizeof(g_state));
    g_state.max_tool_calls = 15;
    size_t max_return_bytes = HARD_MAX_RETURN_BYTES;
    size_t qjs_mem_limit = 11U * 1024U * 1024U;
    g_state.qjs_mem_limit = qjs_mem_limit;

    JSRuntime *rt = JS_NewRuntime();
    if (!rt) {
        char *err = build_error_json("memory_limit_exceeded", "failed to allocate JSRuntime");
        return err ? pack_slice(err, strlen(err)) : 0;
    }

    JS_SetMemoryLimit(rt, qjs_mem_limit);
    JS_SetMaxStackSize(rt, HARD_MAX_QJS_STACK_BYTES);

    JSContext *ctx = JS_NewContext(rt);
    if (!ctx) {
        JS_FreeRuntime(rt);
        char *err = build_error_json("memory_limit_exceeded", "failed to allocate JSContext");
        return err ? pack_slice(err, strlen(err)) : 0;
    }

    /* P3-H2: Copy config into a NUL-terminated buffer before JS_ParseJSON and fail closed
     * if config parsing fails (never silently falling back to loose defaults). */
    char *cfg_buf = (char *)malloc((size_t)config_len + 1U);
    if (!cfg_buf) {
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        char *err = build_error_json("memory_limit_exceeded", "failed to allocate host config buffer");
        return err ? pack_slice(err, strlen(err)) : 0;
    }
    memcpy(cfg_buf, (const void *)(uintptr_t)config_ptr, (size_t)config_len);
    cfg_buf[config_len] = '\0';

    JSValue cfg = JS_ParseJSON(ctx, cfg_buf, (size_t)config_len, "<config>");
    free(cfg_buf);
    if (JS_IsException(cfg) || !JS_IsObject(cfg)) {
        if (JS_IsException(cfg)) {
            JSValue exc = JS_GetException(ctx);
            JS_FreeValue(ctx, exc);
        } else {
            JS_FreeValue(ctx, cfg);
        }
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        char *err = build_error_json("config_parse_error", "failed to parse host sandbox config JSON");
        return err ? pack_slice(err, strlen(err)) : 0;
    }

    JSValue tools_arr = JS_NewArray(ctx);
    uint32_t u32 = 0;
    JSValue v = JS_GetPropertyStr(ctx, cfg, "max_tool_calls");
    if (!JS_IsException(v) && JS_ToUint32(ctx, &u32, v) == 0 && u32 <= 64) {
        g_state.max_tool_calls = u32;
    }
    JS_FreeValue(ctx, v);

    v = JS_GetPropertyStr(ctx, cfg, "max_return_bytes");
    if (!JS_IsException(v) && JS_ToUint32(ctx, &u32, v) == 0 && u32 > 0 && u32 <= HARD_MAX_RETURN_BYTES) {
        max_return_bytes = (size_t)u32;
    }
    JS_FreeValue(ctx, v);

    v = JS_GetPropertyStr(ctx, cfg, "qjs_memory_limit_bytes");
    if (!JS_IsException(v) && JS_ToUint32(ctx, &u32, v) == 0 && u32 >= (2U * 1024U * 1024U) && u32 <= (12U * 1024U * 1024U)) {
        qjs_mem_limit = (size_t)u32;
        g_state.qjs_mem_limit = qjs_mem_limit;
        JS_SetMemoryLimit(rt, qjs_mem_limit);
    }
    JS_FreeValue(ctx, v);

    v = JS_GetPropertyStr(ctx, cfg, "available_tools");
    if (!JS_IsException(v) && JS_IsArray(v)) {
        JS_FreeValue(ctx, tools_arr);
        tools_arr = v;
    } else {
        JS_FreeValue(ctx, v);
    }
    JS_FreeValue(ctx, cfg);

    JSValue global = JS_GetGlobalObject(ctx);

    /* Install silent no-op console so scripts logging do not ReferenceError or leak. */
    JSValue console_obj = JS_NewObject(ctx);
    JS_SetPropertyStr(ctx, console_obj, "log", JS_NewCFunction(ctx, js_console_noop, "log", 0));
    JS_SetPropertyStr(ctx, console_obj, "info", JS_NewCFunction(ctx, js_console_noop, "info", 0));
    JS_SetPropertyStr(ctx, console_obj, "warn", JS_NewCFunction(ctx, js_console_noop, "warn", 0));
    JS_SetPropertyStr(ctx, console_obj, "error", JS_NewCFunction(ctx, js_console_noop, "error", 0));
    JS_SetPropertyStr(ctx, console_obj, "debug", JS_NewCFunction(ctx, js_console_noop, "debug", 0));
    JS_SetPropertyStr(ctx, global, "console", console_obj);

    /* Install frozen `swarm` bridge object (non-writable, non-configurable). */
    JSValue swarm_obj = JS_NewObject(ctx);
    JS_SetPropertyStr(ctx, swarm_obj, "call", JS_NewCFunction(ctx, js_swarm_call, "call", 2));
    JS_SetPropertyStr(ctx, swarm_obj, "tools", tools_arr);

    /* Freeze `swarm` and `swarm.tools` via Object.freeze. */
    JSValue object_ctor = JS_GetPropertyStr(ctx, global, "Object");
    JSValue freeze_fn = JS_GetPropertyStr(ctx, object_ctor, "freeze");
    if (JS_IsFunction(ctx, freeze_fn)) {
        JSValue tools_prop = JS_GetPropertyStr(ctx, swarm_obj, "tools");
        JSValue f1 = JS_Call(ctx, freeze_fn, object_ctor, 1, &tools_prop);
        JS_FreeValue(ctx, f1);
        JS_FreeValue(ctx, tools_prop);
        JSValue f2 = JS_Call(ctx, freeze_fn, object_ctor, 1, &swarm_obj);
        JS_FreeValue(ctx, f2);
    }
    JS_FreeValue(ctx, freeze_fn);
    JS_FreeValue(ctx, object_ctor);

    JS_DefinePropertyValueStr(
        ctx,
        global,
        "swarm",
        JS_DupValue(ctx, swarm_obj),
        JS_PROP_ENUMERABLE
    );
    JS_FreeValue(ctx, global);

    /* Compile script safely as `new AsyncFunction("swarm", script)` (no wrapper breakout). */
    const char *ctor_expr = "Object.getPrototypeOf(async function(){}).constructor";
    JSValue async_ctor = JS_Eval(ctx, ctor_expr, strlen(ctor_expr), "<bootstrap>", JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(async_ctor)) {
        JSValue exc = JS_GetException(ctx);
        const char *code = "script_error";
        char msg[1024];
        classify_js_error(ctx, exc, &code, msg, sizeof(msg));
        JS_FreeValue(ctx, exc);
        JS_FreeValue(ctx, swarm_obj);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        char *err = build_error_json(code, msg);
        return err ? pack_slice(err, strlen(err)) : 0;
    }

    JSValue fn_args[2];
    fn_args[0] = JS_NewString(ctx, "swarm");
    fn_args[1] = JS_NewStringLen(ctx, (const char *)(uintptr_t)script_ptr, (size_t)script_len);
    JSValue user_fn = JS_CallConstructor(ctx, async_ctor, 2, fn_args);
    JS_FreeValue(ctx, fn_args[0]);
    JS_FreeValue(ctx, fn_args[1]);
    JS_FreeValue(ctx, async_ctor);

    if (JS_IsException(user_fn)) {
        JSValue exc = JS_GetException(ctx);
        const char *code = "syntax_error";
        char msg[1024];
        classify_js_error(ctx, exc, &code, msg, sizeof(msg));
        JS_FreeValue(ctx, exc);
        JS_FreeValue(ctx, swarm_obj);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        char *err = build_error_json(code, msg);
        return err ? pack_slice(err, strlen(err)) : 0;
    }

    /* Invoke the async function, returning a root Promise. */
    JSValue root_promise = JS_Call(ctx, user_fn, JS_UNDEFINED, 1, &swarm_obj);
    JS_FreeValue(ctx, user_fn);
    JS_FreeValue(ctx, swarm_obj);

    if (JS_IsException(root_promise)) {
        JSValue exc = JS_GetException(ctx);
        const char *code = "script_error";
        char msg[1024];
        classify_js_error(ctx, exc, &code, msg, sizeof(msg));
        JS_FreeValue(ctx, exc);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        char *err = build_error_json(code, msg);
        return err ? pack_slice(err, strlen(err)) : 0;
    }

    /* Cooperative Promise + WS tool_result event loop. */
    char *out_json = NULL;
    for (;;) {
        JSContext *job_ctx = NULL;
        int job_rc;
        while ((job_rc = JS_ExecutePendingJob(rt, &job_ctx)) > 0) {
            /* drain microtask queue */
        }
        if (job_rc < 0 && job_ctx) {
            JSValue exc = JS_GetException(job_ctx);
            const char *code = "script_error";
            char msg[1024];
            classify_js_error(job_ctx, exc, &code, msg, sizeof(msg));
            JS_FreeValue(job_ctx, exc);
            out_json = build_error_json(code, msg);
            break;
        }

        JSPromiseStateEnum pstate = JS_PromiseState(ctx, root_promise);
        if (pstate == JS_PROMISE_FULFILLED) {
            JSValue res = JS_PromiseResult(ctx, root_promise);
            if (JS_IsUndefined(res)) {
                out_json = build_ok_json("null", 4);
            } else {
                g_state.teardown = 1;
                JSValue serialized = JS_JSONStringify(ctx, res, JS_UNDEFINED, JS_UNDEFINED);
                if (JS_IsException(serialized)) {
                    JSValue exc = JS_GetException(ctx);
                    const char *code = "non_serializable_return";
                    char msg[1024];
                    classify_js_error(ctx, exc, &code, msg, sizeof(msg));
                    if (strcmp(code, "script_error") == 0) {
                        code = "non_serializable_return";
                    }
                    JS_FreeValue(ctx, exc);
                    out_json = build_error_json(code, msg);
                } else if (JS_IsUndefined(serialized)) {
                    out_json = build_ok_json("null", 4);
                } else {
                    size_t slen = 0;
                    const char *sptr = JS_ToCStringLen(ctx, &slen, serialized);
                    if (!sptr) {
                        out_json = build_error_json("memory_limit_exceeded", "failed to serialize return value");
                    } else if (slen > max_return_bytes) {
                        out_json = build_error_json("return_too_large", "serialized JSON return value exceeds max_return_bytes");
                    } else {
                        out_json = build_ok_json(sptr, slen);
                    }
                    if (sptr) JS_FreeCString(ctx, sptr);
                }
                JS_FreeValue(ctx, serialized);
            }
            JS_FreeValue(ctx, res);
            break;
        }

        if (pstate == JS_PROMISE_REJECTED) {
            JSValue reason = JS_PromiseResult(ctx, root_promise);
            const char *code = "script_error";
            char msg[1024];
            classify_js_error(ctx, reason, &code, msg, sizeof(msg));
            JS_FreeValue(ctx, reason);
            out_json = build_error_json(code, msg);
            break;
        }

        if (g_state.pending_count == 0) {
            out_json = build_error_json("unresolved_promise", "script returned a promise that never settles");
            break;
        }

        int32_t n = host_wait_result((uint32_t)(uintptr_t)g_result_buf, (uint32_t)(sizeof(g_result_buf) - 1));
        if (n <= 0 || (size_t)n >= sizeof(g_result_buf)) {
            out_json = build_error_json("host_disconnected", "host WebSocket closed or returned invalid length while waiting for tool_result");
            break;
        }
        g_result_buf[(size_t)n] = '\0';
        if (settle_pending_from_json(ctx, (const char *)g_result_buf, (size_t)n) < 0) {
            out_json = build_error_json("memory_limit_exceeded", "failed to parse or apply tool_result inside guest memory budget");
            break;
        }
    }

    /* Clean up any remaining unresolved promise callbacks before freeing context. */
    for (int i = 0; i < MAX_PENDING_CALLS; i++) {
        if (g_state.pending[i].in_use) {
            JS_FreeValue(ctx, g_state.pending[i].resolve);
            JS_FreeValue(ctx, g_state.pending[i].reject);
            g_state.pending[i].in_use = 0;
        }
    }
    JS_FreeValue(ctx, root_promise);
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);

    if (!out_json) {
        out_json = build_error_json("memory_limit_exceeded", "failed to allocate output envelope");
    }
    return out_json ? pack_slice(out_json, strlen(out_json)) : 0;
}
