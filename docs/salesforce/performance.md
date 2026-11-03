# Performance: Zed fork (release) vs WebStorm + Illuminated Cloud

Measured 2026-11-03 on noltic-crm (803 Apex classes, ~9.3k files), read-only.

| | Zed fork release | WebStorm 2026.2 + IC2 |
|---|---|---|
| Window after launch | ~0.4 s (warm) | not measured (not restarted) |
| Editor process memory (RSS / footprint) | 330–345 MB / 361 MB | 2.68 GB / 4.4 GB (4 projects open) |
| Apex language server | `aer` 556–836 MB, grows while indexing | inside the JVM |
| Total process tree | ~1.2 GB | ~3.0 GB (incl. Claude Agent 107 MB + node) |
| Idle CPU | zed 0–2.5 %, aer ~1 % | webstorm 22 % |

WebStorm had four projects open, so its numbers are an upper bound for one project.
