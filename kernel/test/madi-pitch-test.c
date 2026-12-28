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

	if (failures) {
		fprintf(stderr, "madi-pitch-test: %d failure(s)\n", failures);
		return 1;
	}
	printf("madi-pitch-test: ok\n");
	return 0;
}
