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

## Same 4 projects open (noltic-crm, FreeCadCopilot, HealthMonitorNetwork, Lorerim)

| | Zed fork release | WebStorm + IC2 |
|---|---|---|
| Editor process RSS / footprint | 321 MB / 678 MB | 2.68 GB / 4.4 GB |
| Language servers | aer 562 MB (+ 780 MB leaked duplicate), basedpyright 159 MB, ruff 13 MB | inside the JVM |
| Total process tree | 1.9 GB, ~1.15 GB without the leaked aer | 3.0 GB |
| Idle CPU | zed 2.3 %, aer 0–1 % | 20 % |

Replacing a window's project left the previous `aer` running for the same root.
