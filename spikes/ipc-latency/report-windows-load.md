# ipc-latency report

- CPU load: every core busy (ABYSS_LOAD=1)
- OS: windows x86_64
- Tile: 256x256 RGBA16F (512 KiB); pool 64 slots

## Control round trip (100k pings)

| Transport | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| InProcess | 1.2 µs | 1.3 µs | 1.6 µs | 17.27 ms |
| OutOfProcess | 10.9 µs | 13.8 µs | 16.5 µs | 9.90 ms |

## Tile write throughput (16-tile requests, shared memory)

| Transport | GB/s |
| --- | --- |
| InProcess | 14.39 |
| OutOfProcess | 20.44 |

## Brush loop (120 Hz, 4 tiles + 1 ms compute per frame), request to reply

| Transport | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| InProcess | 1.26 ms | 1.31 ms | 8.09 ms | 11.12 ms |
| OutOfProcess | 1.27 ms | 1.30 ms | 8.76 ms | 14.91 ms |

Added latency out of process: p50 12.3 µs, p99 663.6 µs

## Slider drag (100 requests every 2 ms, 20 ms each)

Coalescing off: one run. Coalescing on: 10 runs, median and worst.

| Transport | Coalesce | Final request latency | Previews run |
| --- | --- | --- | --- |
| InProcess | off | 1811.30 ms | 100 |
| InProcess | on | median 26.49 ms, worst 39.68 ms | 13,13,13,13,13,13,13,14,12,14 |
| OutOfProcess | off | 1799.63 ms | 100 |
| OutOfProcess | on | median 38.43 ms, worst 48.85 ms | 14,14,14,14,14,12,13,13,13,14 |

## Spawn plus handshake (20 runs)

| | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| spawn to Hello | 59.87 ms | 66.13 ms | 100.27 ms | 100.27 ms |

## Hang detection

- Worker blocked for 3 s inside a simulated engine call.
- Pings answered during the hang: 8 of 8 (ping alone cannot detect a hung worker).
- Request deadline 500.00 ms fired at 529.11 ms.

## Kill and restart

- Loss detected via closed channel: 10.74 ms (true)
- Kill to new adapter ready: 82.39 ms

## Read-only lease enforcement

- Adapter wrote to a read-only view: process ended (exit code: 0xc0000005), loss seen: true, after 6.49 ms
- Committed tile intact: true

## Per-tile read-only mappings

| Views | View size | Mapped | Map time | Unmap time | Error |
| --- | --- | --- | --- | --- | --- |
| 1530 | 512 KiB | 1530 | 5.31 ms | 4.42 ms | none |
| 6100 | 512 KiB | 6100 | 26.77 ms | 21.82 ms | none |

Budgets (design doc 3.6): round trip p99 < 1 ms; brush added p99 < 3 ms; slider < 50 ms total; spawn < 200 ms.
