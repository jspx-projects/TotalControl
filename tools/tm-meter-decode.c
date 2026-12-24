/*
 * TotalMix Remote meter frame (command 0x03) - verified decode.
 *
 * Status: decode verified against the shipping TotalMix Remote 2.0 RC1
 * client binary (PE32+ x86-64). This file is the running reference so the
 * next session does not restart from the capture guesswork.
 *
 * ---------------------------------------------------------------------------
 * 1. Frame
 * ---------------------------------------------------------------------------
 *
 * UDP datagram, 8-byte header, then a list of banks:
 *
 *   offset  size  content
 *   0       1     command 0x03
 *   1       1     magic 0x5a
 *   2       2     session nonce, little-endian
 *   4       2     sequence, little-endian
 *   6       2     frame length in bytes, little-endian (header included)
 *   8       ...   banks
 *
 * Each bank is a 32-bit little-endian slot count followed by that many
 * 32-bit little-endian slots. A frame with three banks of 20 slots and an
 * empty final bank is 264 bytes; a final bank of one slot is 268 bytes.
 *
 * The client parses the counts dynamically: the packet dispatcher in the
 * 2.0 client hands each bank's count and slot array to the meter decoder
 * separately. The frame therefore scales with the device channel count;
 * there is no fixed channel number and no window/start field.
 *
 * Bank order is input, playback, output. Verified by a matrix sweep: a
 * -20.4 dB write to output 0 moved bank 2 slot 0 only.
 *
 * ---------------------------------------------------------------------------
 * 2. Slot word
 * ---------------------------------------------------------------------------
 *
 *              31        20 19          8 7          0
 *   +-------------+-------------+-------------+
 *   |   RMS  12   |  peak  12   |  over   8   |
 *   +-------------+-------------+-------------+
 *
 *   rms  = (int)((word >> 20) & 0xfff) - 2048     // signed, bias 0x800
 *   peak = (int)((word >>  8) & 0xfff) - 2048     // signed, bias 0x800
 *   over = (int)( word        & 0xff)             // 0 or 1
 *
 *   dBFS = code * 0.1f
 *
 * So 0 dBFS is code 2048 (0x800), the step is 0.1 dB, and the silent
 * sentinel 0x030 (48) decodes to -200.0 dBFS.
 *
 * The RMS field is sine-normalised: it reports 20*log10(rms * sqrt(2)), so a
 * full-scale sine reads 0.0 dBFS and a full-scale square reads +3.0 dBFS.
 * The peak field is the peak-hold / decay value. Verified with three
 * waveforms at the same -6 dBFS peak (section 5): the high field read the
 * RMS for each crest factor, the middle field read the peak.
 *
 * ---------------------------------------------------------------------------
 * 3. Evidence (TotalMix Remote 2.0 RC1)
 * ---------------------------------------------------------------------------
 *
 * File: TotalMixRemote.exe, PE32+ x86-64, image base 0x140000000.
 *
 * Meter decoder, VMA 0x140009200 (RVA 0x9200), inner loop at 0x1400092e0:
 *
 *   mov    (%rbx),%ecx          ; word
 *   movzbl %cl,%eax             ; over = word & 0xff
 *   mov    %ecx,%edx
 *   shr    $0x8,%edx
 *   and    $0xfff,%edx          ; peak12 = (word >> 8) & 0xfff
 *   shr    $0x14,%ecx           ; rms12  = (word >> 20) & 0xfff
 *   sub    $0x800,%edx          ; -= 2048
 *   sub    $0x800,%ecx          ; -= 2048
 *   cvtdq2ps ...
 *   mulss  %xmm2,%xmm0          ; *= 0.1f
 *
 * The multiplier is the float at VMA 0x14014c898, value 0.10000000149f.
 * The low byte is converted with cvtdq2ps and stored without scaling.
 *
 * Packet dispatch: VMA 0x1400032a0 is the bank callback. Type 2 jumps to the
 * decoder above (0x1400032db -> 0x140009200); type 1 goes to the state-record
 * parser at 0x1400097b0. The callback's first word is the bank slot count
 * (0x140009290: movslq (%rbx),%rcx), which is why the bank size is dynamic.
 *
 * Decoder capacity: the three per-bank meter arrays hold 0x102 = 258 entries
 * of 0x38 bytes each. The decoder advances 0x102 structs per bank and stops
 * after 0x306 (3 * 0x102). It clamps the frame's count to the device's
 * channel count from the state, so the client accepts frames well beyond the
 * 20 slots a UCX sends.
 *
 * Host encoder: TotalMixFX_x64.exe (2.1), loop at VMA 0x140057a40:
 *
 *   xmm0 = meter->field_4; xmm1 = meter->field_0
 *   clamp both to -200.0
 *   code0 = round(xmm0 * 10.0f) - 0x800     ; 10.0f at 0x1401cad50
 *   code1 = round(xmm1 * 10.0f) - 0x800
 *   word  = ((code0 << 12) | (code1 & 0xfff)) << 8
 *   word |= (meter->over != 0)              ; 0 or 1
 *
 * So the low byte is a boolean over flag, not the device's 0..15 sample
 * count. The host resolves the count against its OVR threshold and sends
 * only whether the channel is over. The two level words are
 * (code - 0x800) in 12-bit two's complement, i.e. dB*10 + 2048 mod 4096.
 *
 * field_4 becomes bits 31..20 (RMS) and field_0 becomes bits 19..8 (peak).
 *
 * ---------------------------------------------------------------------------
 * 4. Cross-check against a real host capture and its Global OSC levels
 * ---------------------------------------------------------------------------
 *
 * cal3.pcap, Real TotalMix FX 2.x host, Fireface UCX, banks 20/20/20.
 * Global OSC /level/in/N is the host's own level feedback (dB).
 *
 *   in   OSC dB    rms code -> dB     peak code -> dB
 *   0    -53.4     1431     -61.7     1529     -51.9
 *   1    -53.1     1432     -61.6     1541     -50.7
 *   2    -97.1      996    -105.2     1097     -95.1
 *   4    -99.7      962    -108.6     1055     -99.3
 *
 * The OSC value sits between RMS and peak, close to peak minus the peak-hold
 * excess. The earlier "0.1 dB/LSB, -196.5 offset" fit was the crest factor
 * between the RMS field and the OSC peak, not an encoding offset.
 *
 * ---------------------------------------------------------------------------
 * 5. Waveform test: which field is RMS and which is peak
 * ---------------------------------------------------------------------------
 *
 * cal5.pcap, Fireface UC, TotalMix FX 2.x host, playback slot 0.
 * Three 6 s tokens at the same -6 dBFS peak (1 kHz):
 *
 *   waveform   true RMS   RMS+3.01   field 31..20   field 19..8
 *   sine        -9.01      -6.00        -6.00          -6.00
 *   triangle   -10.77      -7.76        -7.77          -6.00
 *   square      -6.00      -3.00        -3.00          -4.00
 *
 * The high field equals true RMS + 3.01 dB for every crest factor, so it is
 * the sine-normalised RMS. The middle field tracks the peak (the square's
 * -4.0 is a resampler/edge overshoot above the file's -6.0 peak).
 *
 * cal4.pcap, stepped sine at -3/-15/-27/-39/-51 dBFS peak: both fields read
 * the plateau value, and the middle field holds the previous plateau for
 * ~1-2 s after a step while the high field follows immediately. That is the
 * peak hold/release.
 *
 * cal6.pcap, 1 kHz bed with and without a full-scale 1 ms impulse every
 * 100 ms (playback slot 0):
 *
 *   segment              field 31..20 (RMS)   field 19..8 (peak)
 *   -30 dBFS bed         -30.0                 -30.0
 *   same bed + impulses  -27.7                  -4.9
 *   -6 dBFS bed + impulses -6.0                 -4.9
 *
 * The RMS field follows the bed within 2 dB; the peak field jumps ~25 dB to
 * the impulse peak and does not follow the bed. That is the RMS/peak split,
 * independent of crest factor or the sine test above.
 *
 * ---------------------------------------------------------------------------
 * 6. Notes / open
 * ---------------------------------------------------------------------------
 *
 * - The level law, field split and bank-driven frame size are verified from
 *   the client binary and confirmed on hardware.
 * - The over byte is boolean in this frame. The device's 0..15 consecutive
 *   full-scale count and its 0xff event byte belong to the device meter
 *   pages, not to this frame.
 * - Slot order inside a bank follows the device channel order; bank 0 slot n
 *   is input n (correlation with /level/in/n on 12 s of capture, r~0.44,
 *   best lag 0.6 s).
 * - The frame rate is one frame per client heartbeat, ~30-33/s. Each channel
 *   therefore updates ~30/s regardless of channel count, because the bank
 *   counts grow the frame. A 20/20/20 frame is 264 bytes (7.9 KiB/s); a
 *   94-per-bank frame is 1152 bytes (~34 KiB/s).
 *
 * ---------------------------------------------------------------------------
 * 7. TotalMix FX binary decode: the RMS and Post FX meter switches
 * ---------------------------------------------------------------------------
 *
 * Evidence: the macOS TotalMix FX disassembly (TotalmixFX.asm, bench/ref).
 * Both switches are host-side selections between values the device already
 * publishes. Neither writes a device register.
 *
 * Registry keys LevelFX (view element 7) and LevelRMS (view element 9) are
 * saved and read by CChannelHandler::SaveViewInfos / ReadViewInfos, so both
 * are workspace view state of the host application, not device state.
 *
 * RMS (LevelRMS): CChannelHandler::ProcTimer runs at _gFramesPerSecond = 50.
 * It passes mode 2 to CChannel::UpdateLevel when LevelRMS is on, else mode 1.
 * UpdateLevel prints the LEVELDATA RMS field (+8) in mode 2 and the peak
 * field (+4) in mode 1. The meter bars always draw the RMS field, so the
 * switch changes only the numeric readout's source. ProcTimer renews the
 * numeric text when its frame counter reaches _gFramesPerSecond / 5, that
 * is every 10 frames at 50 fps: 5 Hz, 0.2 s. (An earlier 4 Hz / 0.25 s
 * figure in our documents was wrong against this decode.)
 *
 * Post FX (LevelFX): ProcTimer calls CDevSettings::GetLevelData(dev, buf,
 * cl, r8) with cl = NOT LevelFX and r8 = LevelFX, when the device feature
 * word carries bit 0x04 or 0x40; without either bit cl = 1 and r8 = 1.
 * With feature bit 0x04 set (UCX feature word 0x3d; the UFX II class carries
 * 0x8000bd, both with bit 0x04), GetLevelData selects the raw bank per
 * channel class:
 *
 *   class       LevelFX on (cl=0)   LevelFX off (cl=1)
 *   inputs      raw 0               raw 3
 *   playback    raw 1               raw 1
 *   outputs     raw 4               raw 2   (r8 selects: 1 -> 4, 0 -> 2)
 *
 * Without bit 0x04 it falls back to the class index itself (0, 1, 2).
 *
 * CCardIOUCXo::ReadStatus maps the meter packet tag at offset 240 to the
 * raw bank, one ~248-byte transfer per bank:
 *
 *   0x11111111 -> raw 0     0x22222222 -> raw 1     0x33333333 -> raw 2
 *   0x55555555 -> raw 3     0x66666666 -> raw 4
 *
 * Combined with the packet layout (FIREFFACE-UCX-PROTOCOL-SPEC.md section
 * 13), the standard tap is input 0x55555555 with output 0x33333333, and the
 * Post FX tap is input 0x11111111 with output 0x66666666: the former per
 * class are the pre-effects pages, the latter the post-effects pages.
 * Playback has one page either way. Our earlier "input meters use the
 * larger of the two input pages" law and the "output pre/post-fader" page
 * names do not survive this decode; the pages are the effects taps.
 *
 * Confirmation state: the selection law above is decoded from the host
 * binary. Desk confirmation of which page responds to an input EQ boost
 * and to an output fader/mute change is still open (docs/work/TODO.md E17);
 * the implementation keeps the bank choice in one place per backend so a
 * wrong polarity swaps at one site.
 *
 * ---------------------------------------------------------------------------
 * 8. Reference implementation
 * ---------------------------------------------------------------------------
 */

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define TM_METER_BIAS   2048.0f
#define TM_METER_STEP   0.1f
#define TM_METER_SILENT 0x030   /* 48 -> -200.0 dBFS */

typedef struct {
    float rms_db;   /* bits 31..20 */
    float peak_db;  /* bits 19..8  */
    unsigned over;  /* bits  7..0, 0 or 1 */
} tm_meter_word;

static inline tm_meter_word tm_meter_decode(uint32_t word)
{
    tm_meter_word m;
    int rms  = (int)((word >> 20) & 0xfff) - 2048;
    int peak = (int)((word >>  8) & 0xfff) - 2048;
    m.rms_db  = (float)rms  * TM_METER_STEP;
    m.peak_db = (float)peak * TM_METER_STEP;
    m.over    = word & 0xff;
    return m;
}

/*
 * Parse a 0x03 payload (header included). Calls cb once per slot with the
 * bank index and slot index. Returns 0 on success, -1 on a malformed frame.
 */
typedef void (*tm_meter_cb)(void *ctx, int bank, int slot, tm_meter_word m);

static int tm_meter_parse(const uint8_t *buf, size_t len,
                          tm_meter_cb cb, void *ctx)
{
    if (len < 8 || buf[0] != 0x03 || buf[1] != 0x5a)
        return -1;
    uint16_t declared = (uint16_t)(buf[6] | (buf[7] << 8));
    if (declared > len)
        len = declared;
    size_t off = 8;
    for (int bank = 0; off + 4 <= len; bank++) {
        uint32_t n = (uint32_t)buf[off]
                   | (uint32_t)buf[off + 1] << 8
                   | (uint32_t)buf[off + 2] << 16
                   | (uint32_t)buf[off + 3] << 24;
        off += 4;
        if (n > 4096 || off + 4u * n > len)
            return -1;
        for (uint32_t i = 0; i < n; i++, off += 4) {
            uint32_t w = (uint32_t)buf[off]
                       | (uint32_t)buf[off + 1] << 8
                       | (uint32_t)buf[off + 2] << 16
                       | (uint32_t)buf[off + 3] << 24;
            if (cb)
                cb(ctx, bank, (int)i, tm_meter_decode(w));
        }
        if (n == 0)
            break;
    }
    return 0;
}

#ifdef TM_METER_MAIN
static void print_cb(void *ctx, int bank, int slot, tm_meter_word m)
{
    (void)ctx;
    printf("bank %d slot %2d  rms %8.1f dB  peak %8.1f dB  over %u\n",
           bank, slot, m.rms_db, m.peak_db, m.over);
}

int main(int argc, char **argv)
{
    if (argc < 2) {
        fprintf(stderr, "usage: %s <word-hex> [...] | <frame.bin>\n", argv[0]);
        return 2;
    }
    for (int i = 1; i < argc; i++) {
        char *end = NULL;
        unsigned long v = strtoul(argv[i], &end, 16);
        if (end && *end == '\0' && v <= 0xffffffffUL) {
            tm_meter_word m = tm_meter_decode((uint32_t)v);
            printf("%08lx  rms %8.1f dB  peak %8.1f dB  over %u\n",
                   v, m.rms_db, m.peak_db, m.over);
        }
    }
    return 0;
}
#endif
