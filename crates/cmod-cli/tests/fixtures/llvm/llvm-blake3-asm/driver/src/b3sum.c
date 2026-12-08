/* ADR 0005's acceptance driver for the llvm-blake3-asm fixture.
 *
 * Hashes BLAKE3's test-vector input (byte i is i % 251) at six lengths and
 * prints each hash. On x86-64 it also calls each assembly function directly,
 * when the CPU has the instruction set, and compares the result with the
 * portable C function's. Lines starting with "hash " are the same on every
 * target and compiler; "isa " lines say which instruction sets ran.
 *
 * Compiles as C and as C++, with Clang, GCC and MSVC. */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "llvm-c/blake3.h"

#if defined(__x86_64__) || defined(_M_X64)
#define B3_X86_64 1
#endif

#if defined(B3_X86_64)
#if defined(_MSC_VER)
#include <intrin.h>
#endif

#ifdef __cplusplus
extern "C" {
#endif

typedef void compress_fn(uint32_t cv[8], const uint8_t block[64],
                         uint8_t block_len, uint64_t counter, uint8_t flags);
typedef void hash_many_fn(const uint8_t *const *inputs, size_t num_inputs,
                          size_t blocks, const uint32_t key[8],
                          uint64_t counter, bool increment_counter,
                          uint8_t flags, uint8_t flags_start,
                          uint8_t flags_end, uint8_t *out);

/* Defined in blake3_portable.c and in the assembly files. */
compress_fn llvm_blake3_compress_in_place_portable;
compress_fn llvm_blake3_compress_in_place_sse2;
compress_fn llvm_blake3_compress_in_place_sse41;
compress_fn llvm_blake3_compress_in_place_avx512;
hash_many_fn llvm_blake3_hash_many_portable;
hash_many_fn llvm_blake3_hash_many_sse2;
hash_many_fn llvm_blake3_hash_many_sse41;
hash_many_fn llvm_blake3_hash_many_avx2;
hash_many_fn llvm_blake3_hash_many_avx512;

#ifdef __cplusplus
}
#endif

enum isa { SSE2, SSE41, AVX2, AVX512 };

#if defined(_MSC_VER)
/* What __builtin_cpu_supports checks: the CPUID bits, and for AVX2 and
 * AVX-512 that the OS saves the registers (XGETBV). */
static int cpu_has(enum isa isa) {
  int r1[4], r7[4];
  unsigned long long xcr0 = 0;
  __cpuid(r1, 1);
  __cpuidex(r7, 7, 0);
  if (r1[2] & (1 << 27)) /* OSXSAVE */
    xcr0 = _xgetbv(0);
  switch (isa) {
  case SSE2:
    return (r1[3] >> 26) & 1;
  case SSE41:
    return (r1[2] >> 19) & 1;
  case AVX2:
    return (xcr0 & 0x6) == 0x6 && ((r7[1] >> 5) & 1);
  case AVX512:
    return (xcr0 & 0xe6) == 0xe6 && ((r7[1] >> 16) & 1) &&
           ((unsigned)r7[1] >> 31);
  }
  return 0;
}
#else
static int cpu_has(enum isa isa) {
  __builtin_cpu_init();
  switch (isa) {
  case SSE2:
    return __builtin_cpu_supports("sse2");
  case SSE41:
    return __builtin_cpu_supports("sse4.1");
  case AVX2:
    return __builtin_cpu_supports("avx2");
  case AVX512:
    return __builtin_cpu_supports("avx512f") &&
           __builtin_cpu_supports("avx512vl");
  }
  return 0;
}
#endif

static const uint32_t IV[8] = {0x6A09E667UL, 0xBB67AE85UL, 0x3C6EF372UL,
                               0xA54FF53AUL, 0x510E527FUL, 0x9B05688CUL,
                               0x1F83D9ABUL, 0x5BE0CD19UL};

enum { CHUNK_START = 1, CHUNK_END = 2, ROOT = 8 };

/* 17 whole chunks: more than the 16 lanes of AVX-512, so every function
 * also takes its narrower path for the last one. */
enum { CHUNKS = 17, CHUNK_LEN = 1024 };
static uint8_t chunks[CHUNKS][CHUNK_LEN];

static int same_compress(compress_fn *f) {
  uint32_t a[8], b[8];
  int ok = 1;
  for (int len = 0; len <= 64; len += 32) {
    memcpy(a, IV, sizeof a);
    memcpy(b, IV, sizeof b);
    llvm_blake3_compress_in_place_portable(a, chunks[0], (uint8_t)len, 7,
                                           CHUNK_START | CHUNK_END | ROOT);
    f(b, chunks[0], (uint8_t)len, 7, CHUNK_START | CHUNK_END | ROOT);
    ok &= memcmp(a, b, sizeof a) == 0;
  }
  return ok;
}

static int same_hash_many(hash_many_fn *f) {
  static uint8_t a[CHUNKS * 32], b[CHUNKS * 32];
  const uint8_t *inputs[CHUNKS];
  for (int i = 0; i < CHUNKS; i++)
    inputs[i] = chunks[i];
  memset(a, 0, sizeof a);
  memset(b, 1, sizeof b);
  llvm_blake3_hash_many_portable(inputs, CHUNKS, CHUNK_LEN / 64, IV, 3, true,
                                 0, CHUNK_START, CHUNK_END, a);
  f(inputs, CHUNKS, CHUNK_LEN / 64, IV, 3, true, 0, CHUNK_START, CHUNK_END, b);
  return memcmp(a, b, sizeof a) == 0;
}

/* Each instruction set's functions against the portable ones. Returns the
 * number of mismatches. */
static int check_isas(void) {
  static const struct {
    const char *name;
    enum isa isa;
    compress_fn *compress;
    hash_many_fn *hash_many;
  } isas[] = {
      {"sse2", SSE2, llvm_blake3_compress_in_place_sse2,
       llvm_blake3_hash_many_sse2},
      {"sse41", SSE41, llvm_blake3_compress_in_place_sse41,
       llvm_blake3_hash_many_sse41},
      /* BLAKE3 has no AVX2 compress function. */
      {"avx2", AVX2, NULL, llvm_blake3_hash_many_avx2},
      {"avx512", AVX512, llvm_blake3_compress_in_place_avx512,
       llvm_blake3_hash_many_avx512},
  };
  int failed = 0;
  for (int c = 0; c < CHUNKS; c++)
    for (int i = 0; i < CHUNK_LEN; i++)
      chunks[c][i] = (uint8_t)((c * CHUNK_LEN + i) % 251);
  for (size_t i = 0; i < sizeof isas / sizeof isas[0]; i++) {
    if (!cpu_has(isas[i].isa)) {
      printf("isa %s: not run (not supported by this CPU)\n", isas[i].name);
      continue;
    }
    int ok = same_hash_many(isas[i].hash_many) &&
             (isas[i].compress == NULL || same_compress(isas[i].compress));
    printf("isa %s: %s\n", isas[i].name, ok ? "ran, matches portable"
                                             : "ran, MISMATCH");
    failed += !ok;
  }
  return failed;
}
#endif /* B3_X86_64 */

static uint8_t input[65536];

int main(void) {
  static const size_t lengths[] = {0, 1, 3, 1024, 1025, 65536};
  for (size_t i = 0; i < sizeof input; i++)
    input[i] = (uint8_t)(i % 251);
  for (size_t i = 0; i < sizeof lengths / sizeof lengths[0]; i++) {
    llvm_blake3_hasher h;
    uint8_t out[LLVM_BLAKE3_OUT_LEN];
    llvm_blake3_hasher_init(&h);
    llvm_blake3_hasher_update(&h, input, lengths[i]);
    llvm_blake3_hasher_finalize(&h, out, LLVM_BLAKE3_OUT_LEN);
    printf("hash %zu: ", lengths[i]);
    for (int j = 0; j < LLVM_BLAKE3_OUT_LEN; j++)
      printf("%02x", out[j]);
    printf("\n");
  }
#if defined(B3_X86_64)
  return check_isas() == 0 ? 0 : 1;
#else
  printf("isa: none (not x86-64; the assembly is x86-64 only)\n");
  return 0;
#endif
}
