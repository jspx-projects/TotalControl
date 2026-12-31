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

/* Stream-open buffer code on EP0 register 0x10 (FF_REQ_SETTINGS):
 * wValue carries the code, wIndex the 0x7000 bit mask for register
 * bits 12-14, which the write replaces and leaves the rest of the
 * register untouched.  The reference selects the code in two steps
 * at stream start: a size class from the sample rate band and the
 * host "ASIO Latency" preference (registry value, probe config
 * field 0x34, default 1; the module parameter madi_asio_latency
 * carries the same 0..7 selection), then a fixed size-to-code map.
 * Size law: the base size doubles per rate band (0x100 at 50 kHz
 * and below, then 0x200/0x400/0x800/0x1000 above 50/100/200/400
 * kHz); preferences 0-3 keep the base, 4-7 shift it right by
 * 1-4; any other preference takes the band default (0x100 at the
 * lowest band, 0x200, 0x200, 0x400, 0x400 upward).  A companion
 * field takes 8/4/2/1 for preferences 0/1/2/other (4 at 32 kHz for
 * preference 0); the reference stores it beside the size class
 * and no consumer of it appears in the decoded corpus, so the
 * kernel reproduces the size-to-code law only.  The stream-stop
 * transition writes the fixed code 0x4000 under the same mask
 * before the stream stops. */
#define FF_MADI_BUFFER_MASK	0x7000
#define FF_MADI_BUFFER_STOP_CODE	0x4000
#define FF_MADI_BUFFER_STOP_MS	180

static inline u32 ff_madi_buffer_size(u32 rate, u32 pref)
{
	u32 base, dflt;

	if (400000 < rate) {
		base = 0x1000;
		dflt = 0x400;
	} else if (200000 < rate) {
		base = 0x800;
		dflt = 0x400;
	} else if (100000 < rate) {
		base = 0x400;
		dflt = 0x200;
	} else if (50000 < rate) {
		base = 0x200;
		dflt = 0x200;
	} else {
		base = 0x100;
		dflt = 0x100;
	}
	switch (pref) {
	case 0:
	case 1:
	case 2:
	case 3:
		return base;
	case 4:
		return base >> 1;
	case 5:
		return base >> 2;
	case 6:
		return base >> 3;
	case 7:
		return base >> 4;
	default:
		return dflt;
	}
}

static inline u16 ff_madi_buffer_code_for_size(u32 size)
{
	switch (size) {
	case 0x10:
		return 0x6000;
	case 0x20:
		return 0x5000;
	case 0x40:
		return 0x0000;
	case 0x80:
		return 0x1000;
	case 0x100:
		return 0x2000;
	case 0x200:
		return 0x3000;
	case 0x400:
		return 0x4000;
	case 0x800:
		return 0x6000;
	case 0x1000:
		return 0x7000;
	default:
		return 0x2000;
	}
}

static inline u16 ff_madi_buffer_code(u32 rate, u32 pref)
{
	return ff_madi_buffer_code_for_size(ff_madi_buffer_size(rate, pref));
}

#endif /* FF_MADI_PITCH_H */
