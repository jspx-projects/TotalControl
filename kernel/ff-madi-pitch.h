/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * MADI 128-packet pitch framing: the packet-length law.
 *
 * The MADIface family's audio transfers carry 128 isochronous packets
 * per URB.  A packet carries a variable number of sample frames that
 * tracks the device clock fractionally, so the packet lengths follow
 * a deterministic law seeded at stream start:
 *
 *   - eleven URBs from a golden-ratio accumulator (Q32 step below),
 *     the accumulator running across URB boundaries;
 *   - one URB spreading the remainder of the 1536-packet (192 ms)
 *     cycle evenly over its 128 packets.
 *
 * One cycle is 12 URBs = 1536 packets = floor(rate * 1536 / 8000)
 * frames.  Packet byte length is frames * words * 4 on playback
 * (pure audio); capture packets carry the same audio behind a
 * 4-byte header word whose low bits carry the frame count.
 *
 * This header holds the pure law only, free of USB and ALSA, so
 * kernel/test/ can drive it on the host.  The law was reconstructed
 * from the reference driver's stream-setup function (see
 * docs/spec/MULTIFACE-III-PROTOCOL-SPEC.md).
 */
#ifndef FF_MADI_PITCH_H
#define FF_MADI_PITCH_H

#ifdef __KERNEL__
#include <linux/types.h>
#else
#include <stdint.h>
typedef uint16_t u16;
typedef uint32_t u32;
typedef uint64_t u64;
#endif

#define FF_MADI_PACKETS	128	/* packets per URB */
#define FF_MADI_SLOTS	16	/* length-table slots (ring) */
#define FF_MADI_LAW_URBS 12	/* seeded URBs per 1536-packet cycle */
#define FF_MADI_URBS	8	/* URBs in flight per direction */

/* The Q32 accumulator step for one packet, in frames * 2^32.
 * The reference computes high64(C * (rate << 32)) for
 * C = 0x624dd2f1a9fbe77 and then step = ((((rate<<32) - hi) >> 1)
 * + hi) >> 12; step / 2^32 equals rate / 8000.  The high word is
 * formed from 32-bit limbs so no 128-bit product is needed:
 * hi = C1*rate + ((C0*rate) >> 32) with C1/C0 the halves of C. */
static inline u64 ff_madi_step(u32 rate)
{
	const u64 c1 = 0x0624dd2fULL;
	const u64 c0 = 0x1a9fbe77ULL;
	u64 hi = c1 * rate + ((c0 * rate) >> 32);
	u64 x = (u64)rate << 32;

	return ((((x - hi) >> 1) + hi) >> 12);
}

/* Seed the 12 law URBs for one 1536-packet cycle at rate.
 * law[slot][packet] receives the frame count of every packet of
 * the 11 golden URBs (slots 0..10) and the even-spread URB
 * (slot 11).  sum_out[slot] receives each slot's frame sum.
 * Returns the total frames in the cycle, floor(rate*1536/8000). */
static inline u32 ff_madi_seed(u32 rate, u16 *law, u32 *sum_out)
{
	u64 step = ff_madi_step(rate);
	u32 acc = 0;
	u32 total = 0;
	u32 rem, cum, prev, q;
	int slot, i;

	for (slot = 0; slot < 11; slot++) {
		u32 sum = 0;

		for (i = 0; i < FF_MADI_PACKETS; i++) {
			u64 s = (u64)acc + step;
			u32 frames = (u32)(s >> 32);

			acc = (u32)s;
			law[slot * FF_MADI_PACKETS + i] = (u16)frames;
			sum += frames;
		}
		if (sum_out)
			sum_out[slot] = sum;
		total += sum;
	}

	/* The 12th URB spreads the cycle remainder evenly. */
	rem = (u32)(((u64)rate * (FF_MADI_SLOTS - 4) * FF_MADI_PACKETS) /
		    8000) - total;
	cum = rem;
	prev = 0;
	{
		u32 sum = 0;

		for (i = 0; i < FF_MADI_PACKETS; i++) {
			u32 frames;

			q = cum >> 7;
			frames = q - prev;
			prev = q;
			cum += rem;
			law[11 * FF_MADI_PACKETS + i] = (u16)frames;
			sum += frames;
		}
		if (sum_out)
			sum_out[11] = sum;
		total += sum;
	}
	return total;
}

#endif /* FF_MADI_PITCH_H */
