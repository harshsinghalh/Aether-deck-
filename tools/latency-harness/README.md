# Timing evidence

Run `cargo run --locked -p latency-harness -- all < aligned.trace` from the workspace root. Replace `all` with a single metric name for a focused check. The focused mode accepts only rows of that type. An empty stream cannot pass. Exit status 0 means the selected trace checks passed, 1 means a budget failed, and 2 means invalid or insufficient data. No device measurements ship in this directory.

The input contains one observation per line. Start each line with its metric name, then the unsigned decimal integers in the indicated order, separated by ASCII whitespace. There is no header. Keep each series in increasing observation order. Maximum row length is 256 bytes including the newline. The limit is two million samples per series. Feed via a pipe when persistent traces are inappropriate. Exclude media, addresses, identifiers and secrets.

| Metric | Columns after the name | Evidence evaluated |
|---|---|---|
| lan | capture_us scanout_us width height hz | 1920 × 1080 at 120 Hz over measured 5 or 6 GHz Wi-Fi, p95 ≤ 18,000 µs |
| usb | capture_us scanout_us width height hz | Same video mode over USB networking, p95 ≤ 10,000 µs |
| touch | event_us guest_injected_us simultaneous_contacts | Ten contacts active, p99 ≤ 3,000 µs |
| av | observation_us audio_pts_us video_pts_us | Maximum absolute offset ≤ 4,000 µs for at least two hours |
| pacing | observation_us frame_duration_ns layer1_recompositions layer2_recompositions hz | 120 Hz mode, p99 strictly below 8,300,000 ns, zero recompositions on both layers |
| idle | observation_us working_set_bytes cpu_ppm | Tray working set below 25,000,000 bytes and CPU below 5,000 parts per million (0.5%) |
| failover | interface_drop_us first_usable_frame_us direction session_resets | Both directions, maximum ≤ 400,000 µs and zero resets. Use 0 for LAN to USB, 1 for USB to LAN. |

## Measurement practice

- Use a common monotonic time domain for each row. Align remote hardware clocks independently, preserve uncertainty and pair observations by frame or event ID before exporting. A media presentation timestamp, socket arrival or codec enqueue time alone cannot establish physical scanout. Validate scanout using display instrumentation. Touch completion is actual guest acceptance, after event injection.
- Include every expected observation. Clock regression, negative durations and malformed records fail validation. The evaluator cannot establish trace authenticity, physical display timing, actual radio band, completeness, or clock calibration. Preserve those separately in lab records. The local QUIC fixture cannot supply physical latency evidence.
- For data quality this evaluator asks for ≥120 video frames with mean capture cadence within 1% of 120 Hz, ≥100 touch and pacing samples and A/V measurements at least once a second. These are sampling rules, separate from the product budgets. Record the Windows process working set and normalized process CPU while the tray is idle. Use the peak of each. Record Android frame times from frame statistics and recomposition counts from the inspector in matching windows.
- Percentiles use the one-based nearest rank, rounded up. For paired timings the jitter column reports p95 of absolute changes in consecutive latency observations. Maxima use all samples. Never pool measurements from different hosts, modes or test runs into a single series.

The `all` selector checks only the seven rows above. It cannot certify visual quality under loss, storage privacy, signed artifacts, memory erasure or release readiness.
