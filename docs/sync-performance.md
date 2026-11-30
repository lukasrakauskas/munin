# Workspace sync timings

Eight samples per operation on Linux with the Rust debug test profile. The generated workspace contains 1,000 Markdown notes, about 500 KiB total. Network sync was disabled for the measurement to isolate local reconciliation.

| Operation | Before median | Before max | After median | After max |
| --- | ---: | ---: | ---: | ---: |
| Idle UI poll | 4,432.558 ms | 5,407.757 ms | 0.005 ms | 0.067 ms |
| UI poll with an edited buffer | 8,542.748 ms | 11,236.622 ms | 0.035 ms | 0.046 ms |
| Reconciliation with an edited buffer | 8,542.748 ms | 11,236.622 ms | 4,636.757 ms | 5,061.120 ms |

The edited-buffer poll measures how much time that callback takes from UI input processing. The reconciliation row measures from dispatch through completion. The worker skips disk scans at idle unless notified or due for a 30-second audit, and uses filesystem metadata to reuse unchanged note contents between audits. Explicit saves and note switches still wait for reconciliation to finish.

Run the sample locally with:

```sh
cargo test --locked sync_timing_sample -- --ignored --nocapture
```
