/*
 * TotalMix FX 2.1 mouse-wheel fader-step decode - verified curve and
 * implemented wheel law.
 *
 * Status: wheel accumulation, the decoded handler constants, clamping
 * and the RME fader curve below are decoded from TotalMixFX_x64.exe
 * (PE image base 0x140000000; addresses are virtual addresses in the
 * loaded image). The implemented TotalControl wheel law (fixed
 * normalised step 8/1023 per notch, Shift divides by four) matches a
 * TC-client capture of a scrolling TotalMix FX main fader; see
 * CAPTURED below and OPEN POINT. The Shift division is an adopted
 * product rule from knob observation; the capture did not confirm it
 * for the main fader (see CAPTURED).
 * The desktop environment / mouse driver is assumed to apply wheel
 * acceleration before delivering WM_MOUSEWHEEL. The decoded handlers
 * contain no time- or speed-based acceleration term.
 */

#include <math.h>

/* ------------------------------------------------------------------------- */
/* Wheel message handling (verified)                                         */
/* ------------------------------------------------------------------------- */

/*
 * Windows message: WM_MOUSEWHEEL = 0x20a.
 * Wheel delta: signed high word of wParam (param_4 >> 16).
 * WHEEL_DELTA: 120 (0x78) units per detent.
 *
 * Global remainder accumulator: DAT_1405515b0 (short).
 *
 * Handlers:
 *   FUN_1400b3f60  (FUN_1400b3f60)
 *   FUN_1400aa500  (FUN_1400aa500)
 *   FUN_1400c5ec0  (FUN_1400c5ec0)
 *   FUN_140095e30  (FUN_140095e30)
 *
 * Ctrl+wheel (modifier bit 0x8) is reserved for zoom or forwarding and is
 * not a fader step in the decoded fader handlers.
 * Global disable flag: DAT_14062c97c (wheel processing skipped when nonzero).
 *
 * Detent accumulation (wheel_b4 and wheel_ab):
 */
static int wheel_detents(int wheel_delta, short *remainder)
{
    int sum = (short)(wheel_delta + *remainder);
    int detents = sum / 120;
    *remainder = (short)((short)wheel_delta + *remainder - detents * 120);
    return detents;
}

/*
 * Constant step per detent, verified in wheel_b4 (FUN_1400b3f60):
 *   normal: DAT_1401ca818 = 0.25  (double)
 *   Shift:  DAT_1401ca7b8 = 0.1   (double)
 *   upper clamp: DAT_1401caa40 = 6.0 (double, +6 dB)
 *   Shift path multiplies the target by 10.0 (float DAT_1401cad50)
 *   and calls FUN_140158d10 (round-to-nearest). The decompile drops
 *   that call's result path, so the matching scale-back is not
 *   verified from the saved decompile. A float 0.1 sits at
 *   DAT_1401ca5d8; it does not occur in the saved wheel_b4 decompile.
 *
 * wheel_ab (FUN_1400aa500) uses DAT_1401ca818 = 0.25 per detent, clamps
 * above at +6 dB (DAT_1401caa40), and replaces targets below the fader floor
 * with DAT_1401cb164 = -300.0.
 *
 * Pointer drag in both handlers uses pixels * 0.25 dB, and * 0.1 when Shift
 * is held.
 */
static const double wheel_step_normal_db = 0.25;  /* 0x1401ca818 */
static const double wheel_step_shift_db  = 0.10;  /* 0x1401ca7b8 */
static const double fader_top_db         = 6.0;   /* 0x1401caa40 */
static const float  fader_floor_db       = -65.0f;/* 0x1401cb140 */
static const double fader_floor_clamp_db = -65.1; /* 0x1401cb078 */
static const float  fader_mute_floor_db  = -300.0f;/* 0x1401cb164 */

/* ------------------------------------------------------------------------- */
/* RME fader curve (verified)                                                */
/* ------------------------------------------------------------------------- */

/*
 * Normalised fader position p in [0, 1]; f = p * 1023.
 * Knee: dB = -6 at f = 649 (0x289).
 *
 * dB(f):
 *   f >= 649: 0.0320855615 * f - 26.8235294118
 *   f <  649: -f*f / 11033 + 0.1497326203 * f - 65
 *
 * Constants in image:
 *   0x1401ca5bc float  0.0320855615
 *   0x1401cada4 float  26.8235294118
 *   0x1401ca738 double 0.0320855615
 *   0x1401cab20 double 26.8235294118
 *   0x1401caf3c float  11033.0
 *   0x1401ca52c float  1/11033 (9.06372e-5)
 *   0x1401ca5f8 float  0.1497326203
 *   0x1401cae18 float  65.0
 *   0x1401cacc0 double 1023.0
 *   0x1401caf24 float  1023.0
 *   0x1401caf0c float  649.0
 *   0x1401cb0f8 float  -6.0 (knee threshold)
 *
 * Inverse position f(dB), used by the float converter at 0x1400c9210
 * (also implemented in double form at 0x1400c9290):
 *   dB >= -6: (dB + 26.8235294118) / 0.0320855615
 *   dB <  -6: 826 - sqrt(-34869 - 11033 * dB)
 * Constants:
 *   0x1401cada4 = 26.8235294118
 *   0x1401cadc4 = 31.166668 (= 1 / 0.0320855615)
 *   0x1401caf14 = 826
 *   0x1401cb170 = -34869
 *   0x1401caf24 = 1023
 * Result is divided by 1023 and clamped to [0, 1].
 *
 * Norm-to-dB inline form (0x1400cdc98/0x1400cdcce, MIDI 0x1400b6bb0):
 *   f = p * 1023
 *   if f >= 649: 0.0320855615*f - 26.8235294118
 *   else:        0.1497326203*f - (1/11033)*f*f - 65.0
 */
static float rme_db_to_norm(float db)
{
    double f;
    if (db < -6.0f) {
        f = 826.0 - sqrt(-34869.0 - 11033.0 * (double)db);
    } else {
        f = ((double)db + 26.8235294118) / 0.0320855615;
    }
    f /= 1023.0;
    if (f > 1.0) f = 1.0;
    if (f < 0.0) f = 0.0;
    return (float)f;
}

static float rme_norm_to_db(float norm)
{
    float f = norm * 1023.0f;
    if (f >= 649.0f) {
        return 0.0320855615f * f - 26.8235294118f;
    }
    return -f * f / 11033.0f + 0.1497326203f * f - 65.0f;
}

/* Derivative dB per unit normalised position p (1023 * dB/df). */
static float rme_db_per_norm(float db)
{
    float f = rme_db_to_norm(db) * 1023.0f;
    if (f >= 649.0f) {
        return 1023.0f * 0.0320855615f;
    }
    return 1023.0f * (0.1497326203f - 2.0f * f / 11033.0f);
}

/* ------------------------------------------------------------------------- */
/* Step sizes through the RME curve                                          */
/* ------------------------------------------------------------------------- */

/*
 * A fixed normalised-position step s produces
 *   delta_dB = rme_db_per_norm(db) * s.
 *
 * Derivative values (dB per normalised unit):
 *   -65 dB: 153.18      -50 dB: 133.31
 *   -20 dB:  79.93      -6 dB and above: 32.82
 *
 * User measurements in TMFX (USB wheel, one notch):
 *   lowest level ~1.1 dB
 *   around -20 dB ~0.6 dB
 *   around   0 dB ~0.3 dB
 *   Shift ~half
 *
 * Implied normalised step from measurements:
 *   -65 dB: 0.0072     -50 dB: 0.0083
 *   -20 dB: 0.0075       0 dB: 0.0091
 * => s ~ 0.008 normalised units (~8 of 1023 fader units), e.g. 1/128:
 *
 *   dB       derivative   s=1/128   observed
 *   -65 dB    153.18      1.20 dB    ~1.1 dB
 *   -50 dB    133.31      1.04 dB    ~1.1 dB (lowest region)
 *   -20 dB     79.93      0.62 dB    ~0.6 dB
 *     0 dB     32.82      0.26 dB    ~0.3 dB
 *
 * Shift at half the position step gives half the dB step at every level.
 */

/* ------------------------------------------------------------------------- */
/* Implemented TotalControl wheel law                                        */
/* ------------------------------------------------------------------------- */

/*
 * One notch moves the normalised position by 8/1023 (eight fader units).
 * Shift divides the step by four. Trackpad pixels count as twentieths
 * of a notch on faders and knobs, and as fortieths on matrix cells.
 * The result is clamped to the control's own range.
 *
 * Applies to: channel faders, FX send and FX return faders, FX section
 * volume faders (all one fader widget), the Trim, FX send and FX
 * return dB knobs, and matrix cells. Drawing and dragging keep their
 * own position maps; only the wheel steps in normalised position.
 * Does not apply to: pan, width, input gain, EQ frequency/Q/gain,
 * dynamics, FX parameter knobs, the pitch slider (no Shift fine
 * mode), page scrollbars, and the Control Room 0.5 dB grid controls
 * (one grid step per notch).
 */
static float rme_wheel_step(float norm, float notches, int shift)
{
    float step = notches * (8.0f / 1023.0f);
    if (shift) {
        step /= 4.0f;
    }
    norm += step;
    if (norm > 1.0f) norm = 1.0f;
    if (norm < 0.0f) norm = 0.0f;
    return norm;
}

/* ------------------------------------------------------------------------- */
/* CAPTURED: TotalMix FX main fader wheel steps (2026-12-20)                 */
/* ------------------------------------------------------------------------- */

/*
 * Method: the output fader record (block 4, element bit 9, property 0)
 * was set to an exact level with the TotalControl server in client
 * mode, the operator scrolled the main fader in TotalMix FX on the
 * Windows VM, and the record was read back with the same client.
 * Notch counts are the operator's count of physical wheel clicks.
 * The VM wheel path may deliver partial detents into the handler's
 * global remainder accumulator, so ±half a detent of noise is
 * expected per measurement.
 *
 *   start     input              observed   curve 8/1023   flat .5   flat .25
 *   mute      3 clicks up        -61.53     -61.46         -63.5     -64.25
 *   -20.0     5 clicks up        -16.86     -17.01         -17.5     -18.75
 *   -20.0     net 2 plain up     -18.55     -18.77         -19.0     -19.5
 *     0.0     1 shift click up    +0.231      +0.257        +0.5      +0.25
 *   -20.0     3 shift clicks up  -17.98     -18.18 plain   -19.53    n/a
 *
 * Conclusions:
 *   - The level-dependent (curve) step holds at every level tested.
 *     Both flat laws fall outside the noise at mute and at -20 dB.
 *   - Shift clicks moved plain-sized steps. Shift division by four
 *     is excluded for this fader under VM wheel delivery. Whether
 *     native Windows delivery differs is not decided by this capture.
 */

/* ------------------------------------------------------------------------- */
/* OPEN POINT                                                                */
/* ------------------------------------------------------------------------- */

/*
 * The decoded WM_MOUSEWHEEL branches in FUN_1400b3f60 and FUN_1400aa500 add
 * a constant 0.25 dB per detent (0.1 dB with Shift in FUN_1400b3f60), clamp
 * to +6 dB, and hand the target to the channel setter (FUN_1400b2730 /
 * FUN_1400a92d0). Those constants alone produce a flat 0.25 dB step at all
 * levels and do not reproduce the captured level-dependent steps.
 * The capture above ties the observed main fader to a fixed
 * normalised step of 8/1023 within ±half a detent. The handler or
 * fader-position path that turns a wheel notch into that step is
 * still not identified in the saved decodes: neither handler above
 * contains it. List it here as open until a trace ties the main
 * fader window procedure to this step. The Shift behaviour of that
 * same path is likewise open under native Windows delivery.
 */
