// SPDX-License-Identifier: GPL-2.0-only
/*
 * Host test for the MADI pitch packet-length law (ff-madi-pitch.h).
 *
 *   make -C kernel test
 *
 * The law must reproduce the reference stream setup: a Q32 step of
 * rate/8000 frames per packet over eleven URBs, then an even-spread
 * twelfth URB, totalling floor(rate * 1536 / 8000) frames per cycle.
 * Packet byte lengths for the Multiface III word counts (24/16/12)
 * must stay inside the descriptor packet maxima in both directions
 * (IN 0xc00 with the 4-byte header word, OUT 0xa58 pure audio).
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../ff-madi-pitch.h"

static int failures;

#define CHECK(cond, ...) do {						\
	if (!(cond)) {							\
		failures++;						\
		fprintf(stderr, "FAIL %s:%d: ", __func__, __LINE__);	\
		fprintf(stderr, __VA_ARGS__);				\
		fputc('\n', stderr);					\
	}								\
} while (0)

static u16 law[FF_MADI_LAW_URBS][FF_MADI_PACKETS];
static unsigned int sum[FF_MADI_SLOTS];

static unsigned int words_for(unsigned int rate)
{
	if (rate <= 48000)
		return 24;
	if (rate <= 96000)
		return 16;
	return 12;
}

static void test_rate(unsigned int rate)
{
	unsigned int total, alt_total = 0, i, slot, max_bytes_out = 0;
	unsigned int words = words_for(rate);
	u64 step = ff_madi_step(rate);

	/* The step is rate/8000 in Q32, to within one Q32 ulp
	 * (the reference truncates in its final shifts). */
	{
		u64 prod = step * 8000ull;
		u64 want = (u64)rate << 32;
		u64 diff = prod > want ? prod - want : want - prod;

		CHECK(diff < 8000ull,
		      "rate %u: step %llu off the Q32 value by %llu",
		      rate, (unsigned long long)step,
		      (unsigned long long)diff);
	}

	memset(law, 0, sizeof(law));
	memset(sum, 0, sizeof(sum));
	total = ff_madi_seed(rate, &law[0][0], sum);
	CHECK(total == rate * 1536 / 8000,
	      "rate %u: cycle total %u, want %u", rate, total,
	      rate * 1536 / 8000);

	for (slot = 0; slot < FF_MADI_LAW_URBS; slot++) {
		unsigned int slot_sum = 0;

		for (i = 0; i < FF_MADI_PACKETS; i++) {
			unsigned int f = law[slot][i];
			unsigned int fl = rate / 8000;
			unsigned int bytes_out, bytes_in;

			slot_sum += f;
			/* Every packet count is the floor or the
			 * ceiling of the per-packet average. */
			CHECK(f == fl || f == fl + 1 || rate % 8000 == 0,
			      "rate %u slot %u pkt %u: frames %u, avg %u.%u",
			      rate, slot, i, f, fl, rate % 8000);
			bytes_out = f * words * 4;
			bytes_in = f * words * 4 + 4;
			if (bytes_out > max_bytes_out)
				max_bytes_out = bytes_out;
			CHECK(bytes_out <= 0xa58,
			      "rate %u: OUT packet %u bytes over 0xa58",
			      rate, bytes_out);
			CHECK(bytes_in <= 0xc00,
			      "rate %u: IN packet %u bytes over 0xc00",
			      rate, bytes_in);
		}
		CHECK(sum[slot] == slot_sum,
		"rate %u slot %u: sum table %u, table %u", rate, slot,
		      sum[slot], slot_sum);
		alt_total += slot_sum;
	}
	CHECK(alt_total == total, "rate %u: law total %u, want %u",
	      rate, alt_total, total);
}

int main(void)
{
	static const unsigned int rates[] = {
		32000, 44100, 48000, 64000, 88200, 96000, 128000,
		176400, 192000,
	};
	unsigned int i;

	for (i = 0; i < sizeof(rates) / sizeof(rates[0]); i++)
		test_rate(rates[i]);

	/* Spot counts validated against the reference setup: at
	 * 48000 Hz every golden packet is exactly 6 frames and the
	 * even-spread URB is 768 frames (6 per packet). */
	ff_madi_seed(48000, &law[0][0], sum);
	for (i = 0; i < FF_MADI_PACKETS; i++) {
		CHECK(law[0][i] == 6, "48k golden pkt %u: %u frames", i,
		      law[0][i]);
		CHECK(law[11][i] == 6, "48k even pkt %u: %u frames", i,
		      law[11][i]);
	}

	/* Stream-open buffer code: size class by rate band and
	 * ASIO Latency preference, then the fixed size-to-code map
	 * (including its duplicates and the zero code for 0x40).
	 * Default preference 1 keeps the base size at every band. */
	{
		static const struct { unsigned int rate; u16 code; } bc[] = {
			{ 32000, 0x2000 }, { 44100, 0x2000 },
			{ 48000, 0x2000 }, { 50000, 0x2000 },
			{ 50001, 0x3000 }, { 88200, 0x3000 },
			{ 96000, 0x3000 }, { 100000, 0x3000 },
			{ 100001, 0x4000 }, { 176400, 0x4000 },
			{ 192000, 0x4000 }, { 200000, 0x4000 },
			{ 200001, 0x6000 }, { 400000, 0x6000 },
			{ 400001, 0x7000 },
		};
		/* Full table: base 0x100<<band for prefs 0-3, then
		 * >>1..>>4 for prefs 4-7; out-of-range takes the band
		 * default size. */
		static const struct { unsigned int rate; u32 pref; u32 size; } tbl[] = {
			{ 48000, 0, 0x100 }, { 48000, 3, 0x100 },
			{ 48000, 4, 0x80 }, { 48000, 5, 0x40 },
			{ 48000, 6, 0x20 }, { 48000, 7, 0x10 },
			{ 48000, 8, 0x100 },
			{ 88200, 0, 0x200 }, { 88200, 4, 0x100 },
			{ 88200, 7, 0x20 }, { 88200, 99, 0x200 },
			{ 176400, 2, 0x400 }, { 176400, 4, 0x200 },
			{ 176400, 5, 0x100 }, { 176400, 7, 0x40 },
			{ 176400, 8, 0x200 },
			{ 256000, 1, 0x800 }, { 256000, 4, 0x400 },
			{ 256000, 7, 0x80 }, { 256000, 8, 0x400 },
			{ 512000, 3, 0x1000 }, { 512000, 4, 0x800 },
			{ 512000, 7, 0x100 }, { 512000, 9, 0x400 },
		};
		static const struct { u32 size; u16 code; } mp[] = {
			{ 0x10, 0x6000 }, { 0x20, 0x5000 },
			{ 0x40, 0x0000 }, { 0x80, 0x1000 },
			{ 0x100, 0x2000 }, { 0x200, 0x3000 },
			{ 0x400, 0x4000 }, { 0x800, 0x6000 },
			{ 0x1000, 0x7000 }, { 0x33, 0x2000 },
		};
		unsigned int j;

		for (j = 0; j < sizeof(bc) / sizeof(bc[0]); j++)
			CHECK(ff_madi_buffer_code(bc[j].rate, 1) == bc[j].code,
			      "buffer code rate %u pref 1: %#x want %#x",
			      bc[j].rate,
			      ff_madi_buffer_code(bc[j].rate, 1),
			      bc[j].code);
		for (j = 0; j < sizeof(tbl) / sizeof(tbl[0]); j++)
			CHECK(ff_madi_buffer_size(tbl[j].rate, tbl[j].pref) ==
				      tbl[j].size,
			      "buffer size rate %u pref %u: %#x want %#x",
			      tbl[j].rate, tbl[j].pref,
			      ff_madi_buffer_size(tbl[j].rate, tbl[j].pref),
			      tbl[j].size);
		for (j = 0; j < sizeof(mp) / sizeof(mp[0]); j++)
			CHECK(ff_madi_buffer_code_for_size(mp[j].size) ==
				      mp[j].code,
			      "buffer code size %#x: %#x want %#x",
			      mp[j].size,
			      ff_madi_buffer_code_for_size(mp[j].size),
			      mp[j].code);
		/* Spot end-to-end codes off the default preference. */
		CHECK(ff_madi_buffer_code(48000, 7) == 0x6000,
		      "48k pref7 code %#x", ff_madi_buffer_code(48000, 7));
		CHECK(ff_madi_buffer_code(48000, 5) == 0x0000,
		      "48k pref5 code %#x", ff_madi_buffer_code(48000, 5));
		CHECK(ff_madi_buffer_code(176400, 4) == 0x3000,
		      "176k pref4 code %#x",
		      ff_madi_buffer_code(176400, 4));
		CHECK(FF_MADI_BUFFER_STOP_CODE == 0x4000,
		      "stop buffer code %#x", FF_MADI_BUFFER_STOP_CODE);
		CHECK(FF_MADI_BUFFER_MASK == 0x7000,
		      "buffer mask %#x", FF_MADI_BUFFER_MASK);
	}

	if (failures) {
		fprintf(stderr, "madi-pitch-test: %d failure(s)\n", failures);
		return 1;
	}
	printf("madi-pitch-test: ok\n");
	return 0;
}
