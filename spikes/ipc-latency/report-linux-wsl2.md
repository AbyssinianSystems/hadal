# ipc-latency report

- OS: linux x86_64
- Tile: 256x256 RGBA16F (512 KiB); pool 64 slots

## Control round trip (100k pings)

| Transport | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| InProcess | 31.0 µs | 48.4 µs | 59.0 µs | 599.6 µs |
| OutOfProcess | 36.7 µs | 63.6 µs | 75.5 µs | 2.04 ms |

## Tile write throughput (16-tile requests, shared memory)

| Transport | GB/s |
| --- | --- |
| InProcess | 19.47 |
| OutOfProcess | 17.23 |

## Brush loop (120 Hz, 4 tiles + 1 ms compute per frame), request to reply

| Transport | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| InProcess | 1.47 ms | 1.88 ms | 1.94 ms | 2.00 ms |
| OutOfProcess | 1.34 ms | 1.83 ms | 1.98 ms | 2.03 ms |

Added latency out of process: p50 0.0 µs, p99 43.0 µs

## Slider drag (100 requests every 2 ms, 20 ms each)

| Transport | Coalesce | Final request latency | Previews run |
| --- | --- | --- | --- |
| InProcess | off | 1792.90 ms | 100 |
| InProcess | on | 28.44 ms | 12 |
| OutOfProcess | off | 1795.88 ms | 100 |
| OutOfProcess | on | 26.06 ms | 12 |

## Spawn plus handshake (20 runs)

| | p50 | p95 | p99 | max |
| --- | --- | --- | --- | --- |
| spawn to Hello | 515.6 µs | 738.8 µs | 811.0 µs | 811.0 µs |

## Hang detection

- Worker blocked for 3 s inside a simulated engine call.
- Pings answered during the hang: 10 of 10 (ping alone cannot detect a hung worker).
- Request deadline 500.00 ms fired at 515.94 ms.

## Kill and restart

- Loss detected via closed channel: 347.0 µs (true)
- Kill to new adapter ready: 1.71 ms

## Read-only lease enforcement

- Adapter wrote to a read-only view: process ended (signal: 11 (SIGSEGV) (core dumped)), loss seen: true, after 13.13 ms
- Committed tile intact: true

## Per-tile read-only mappings

| Views | View size | Mapped | Map time | Unmap time | Error |
| --- | --- | --- | --- | --- | --- |
| 1530 | 512 KiB | 1530 | 7.25 ms | 3.54 ms | none |
| 6100 | 512 KiB | 6100 | 48.65 ms | 21.61 ms | none |

Budgets (design doc 3.6): round trip p99 < 1 ms; brush added p99 < 3 ms; slider < 50 ms total; spawn < 200 ms.
