# ipc-latency report

- CPU load: idle
- OS: windows x86_64
- Tile: 256x256 RGBA16F (512 KiB); pool 64 slots

## Control round trip (100k pings)

| Transport | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| InProcess | 0.9 µs | 1.2 µs | 1.5 µs | 480.3 µs |
| OutOfProcess | 14.9 µs | 16.9 µs | 22.8 µs | 643.6 µs |

## Tile write throughput (16-tile requests, shared memory)

| Transport | GB/s |
| --- | --- |
| InProcess | 20.44 |
| OutOfProcess | 20.83 |

## Brush loop (120 Hz, 4 tiles + 1 ms compute per frame), request to reply

| Transport | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| InProcess | 1.18 ms | 1.28 ms | 1.33 ms | 1.50 ms |
| OutOfProcess | 1.20 ms | 1.27 ms | 1.34 ms | 1.49 ms |

Added latency out of process: p50 19.5 µs, p99 14.3 µs

## Slider drag (100 requests every 2 ms, 20 ms each)

Coalescing off: one run. Coalescing on: 10 runs, median and worst.

| Transport | Coalesce | Final request latency | Previews run |
| --- | --- | --- | --- |
| InProcess | off | 1765.91 ms | 100 |
| InProcess | on | median 30.68 ms, worst 37.69 ms | 14,14,14,14,14,14,14,14,14,14 |
| OutOfProcess | off | 1750.98 ms | 100 |
| OutOfProcess | on | median 31.07 ms, worst 35.19 ms | 14,14,14,14,14,14,14,14,14,14 |

## Spawn plus handshake (20 runs)

| | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| spawn to Hello | 5.48 ms | 5.82 ms | 5.96 ms | 5.96 ms |

## Hang detection

- Worker blocked for 3 s inside a simulated engine call.
- Pings answered during the hang: 10 of 10 (ping alone cannot detect a hung worker).
- Request deadline 500.00 ms fired at 503.14 ms.

## Kill and restart

- Loss detected via closed channel: 793.1 µs (true)
- Kill to new adapter ready: 10.20 ms

## Read-only lease enforcement

- Adapter wrote to a read-only view: process ended (exit code: 0xc0000005), loss seen: true, after 717.1 µs
- Committed tile intact: true

## Per-tile read-only mappings

| Views | View size | Mapped | Map time | Unmap time | Error |
| --- | --- | --- | --- | --- | --- |
| 1530 | 512 KiB | 1530 | 3.92 ms | 3.13 ms | none |
| 6100 | 512 KiB | 6100 | 15.79 ms | 11.89 ms | none |

Budgets (design doc 3.6): round trip p99 < 1 ms; brush added p99 < 3 ms; slider < 50 ms total; spawn < 200 ms.
