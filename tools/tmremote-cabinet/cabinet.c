#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>

typedef struct { DWORD algo; } decompressor_t;
BOOL WINAPI Decompress(void *, const void *, SIZE_T, void *, SIZE_T, SIZE_T *);

static void note(const char *fmt, ...) {
    FILE *f = fopen("C:\\cabproxy.log", "a");
    if (!f) return;
    va_list ap; va_start(ap, fmt); vfprintf(f, fmt, ap); va_end(ap);
    fputc('\n', f); fclose(f);
}

/* ---- XPRESS Huffman (Windows compression format 4) ---- */
typedef struct { int child[2]; int symbol; } Node;
typedef struct { uint32_t mask; int bits; const uint8_t *p, *end; } Bits;

static uint16_t rd16(Bits *b) {
    if (b->p + 2 > b->end) return 0;
    uint16_t v = (uint16_t)(b->p[0] | (b->p[1] << 8));
    b->p += 2;
    return v;
}
static void bits_init(Bits *b, const uint8_t *p, const uint8_t *end) {
    b->p = p; b->end = end;
    b->mask = ((uint32_t)rd16(b) << 16) + rd16(b);
    b->bits = 32;
}
static int lookup(Bits *b, int n) { return n ? (int)(b->mask >> (32 - n)) : 0; }
static void skip(Bits *b, int n) {
    b->mask = (b->mask << n) & 0xFFFFFFFFu;
    b->bits -= n;
    if (b->bits < 16) {
        b->mask += (uint32_t)rd16(b) << (16 - b->bits);
        b->bits += 16;
    }
}
static int decode(Bits *b, Node *nodes) {
    int n = 0;
    while (nodes[n].symbol < 0) {
        int bit = lookup(b, 1);
        skip(b, 1);
        n = nodes[n].child[bit];
        if (n < 0) return -1;
    }
    return nodes[n].symbol;
}
typedef struct { int len, sym; } Sym;
static int cmp_sym(const void *a, const void *b) {
    const Sym *x = (const Sym *)a, *y = (const Sym *)b;
    if (x->len != y->len) return x->len - y->len;
    return x->sym - y->sym;
}
static int build_tree(const uint8_t *table, Node *nodes, int max_nodes) {
    Sym syms[512];
    for (int i = 0; i < 256; i++) {
        syms[i * 2]     = (Sym){ table[i] & 0x0F, i * 2 };
        syms[i * 2 + 1] = (Sym){ (table[i] >> 4) & 0x0F, i * 2 + 1 };
    }
    qsort(syms, 512, sizeof(Sym), cmp_sym);
    for (int i = 0; i < max_nodes; i++) {
        nodes[i].child[0] = nodes[i].child[1] = -1;
        nodes[i].symbol = -1;
    }
    int count = 1;
    uint32_t mask = 0;
    int bits = 1;
    for (int i = 0; i < 512; i++) {
        int len = syms[i].len;
        if (!len) continue;
        mask = (mask << (len - bits)) & 0xFFFFFFFFu;
        bits = len;
        int node = 0;
        for (int b = len - 1; b >= 0; b--) {
            int bit = (mask >> b) & 1;
            if (nodes[node].child[bit] < 0) {
                if (count >= max_nodes) return -1;
                nodes[node].child[bit] = count++;
            }
            node = nodes[node].child[bit];
        }
        if (nodes[node].symbol >= 0) return -1;
        nodes[node].symbol = syms[i].sym;
        mask += 1;
    }
    return 0;
}
static long xpress_decompress(const uint8_t *in, size_t in_len, size_t skip_bytes,
                              uint8_t *out, size_t out_len) {
    enum { MAX_NODES = 16384 };
    Node *nodes = (Node *)HeapAlloc(GetProcessHeap(), 0, sizeof(Node) * MAX_NODES);
    if (!nodes) return -1;
    size_t ip = skip_bytes, op = 0;
    long result = -1;
    while (ip < in_len && op < out_len) {
        if (ip + 256 > in_len) break;
        if (build_tree(in + ip, nodes, MAX_NODES) < 0) goto done;
        ip += 256;
        Bits b; bits_init(&b, in + ip, in + in_len);
        size_t chunk = 0;
        while (chunk < 65536 && b.p < in + in_len && op < out_len) {
            int sym = decode(&b, nodes);
            if (sym < 0) goto done;
            if (sym < 256) {
                out[op++] = (uint8_t)sym;
                chunk++;
            } else {
                int s = sym - 256;
                int len = s & 0x0F;
                int ob = s >> 4;
                size_t offset = ((size_t)1 << ob) + (size_t)lookup(&b, ob);
                if (len == 15) {
                    if (b.p >= b.end) goto done;
                    len = *b.p++ + 15;
                    if (len == 270) len = rd16(&b);
                }
                skip(&b, ob);
                len += 3;
                if (offset == 0 || offset > op) goto done;
                size_t n = (size_t)len;
                if (n > out_len - op) n = out_len - op;
                size_t src = op - offset;
                for (size_t i = 0; i < n; i++) out[op++] = out[src++];
                chunk += (size_t)len;
            }
        }
        ip = (size_t)(b.p - in);
    }
    result = (long)op;
done:
    HeapFree(GetProcessHeap(), 0, nodes);
    return result;
}

/* ---- Cabinet.dll proxy: Compression API ---- */
BOOL WINAPI DllMain(HINSTANCE inst, DWORD reason, LPVOID reserved) {
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        note("DllMain attach base=%p Decompress=%p", (void *)inst, (void *)&Decompress);
        DisableThreadLibraryCalls(inst);
    }
    return TRUE;
}

BOOL WINAPI CreateDecompressor(DWORD algo, void *alloc, void **handle) {
    (void)alloc;
    note("Create enter algo=%lu handle=%p", (unsigned long)algo, (void *)handle);
    if (algo != 4 || !handle) { note("Create bad args"); return FALSE; }
    decompressor_t *d = (decompressor_t *)HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, sizeof(*d));
    if (!d) return FALSE;
    d->algo = algo;
    *handle = d;
    note("Create return TRUE handle=%p", (void *)d);
    return TRUE;
}

BOOL WINAPI Decompress(void *handle, const void *in, SIZE_T in_len, void *out, SIZE_T out_len, SIZE_T *final) {
    note("Decompress enter handle=%p in_len=%llu out_len=%llu",
         handle, (unsigned long long)in_len, (unsigned long long)out_len);
    if (!handle || !in || !out || !final) return FALSE;
    const uint8_t *p = (const uint8_t *)in;
    size_t skip = 0;
    if (in_len > 28 && p[0] == 0x0a && p[1] == 0x51 && p[2] == 0xe5 && p[3] == 0xc0) skip = 28;
    long got = xpress_decompress(p, in_len, skip, (uint8_t *)out, out_len);
    note("Decompress decoded=%ld skip=%zu", got, skip);
    if (got <= 0) return FALSE;
    *final = (SIZE_T)got;
    return TRUE;
}

BOOL WINAPI CloseDecompressor(void *handle) {
    note("Close enter handle=%p", handle);
    if (handle) HeapFree(GetProcessHeap(), 0, handle);
    return TRUE;
}
