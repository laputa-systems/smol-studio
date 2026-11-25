Keep pull request reviews private in the conversation. Never submit a GitHub review, approval, request for changes, or inline review comment on the user's behalf.

When a change affects a benchmarked workflow, rerun the affected workloads on Studio and Docker Desktop on the same host and include the results in the same change, even when performance is unchanged or worse. Test the desktop apps one at a time. Commit the raw samples, exact versions, and reproduction steps. Update any README figures that depend on those measurements. Keep historical measurements labeled with the build that produced them.

For idle-energy comparisons, record the workload, VM limits, Kubernetes state, warm-up, timed interval, and which processes the counters include. Publish joules, elapsed seconds, and average milliwatts for each independent run. Keep short samples labeled and state what was measured before making energy or battery claims.

Contribute runtime and guest-kernel improvements to smolvm and its dependencies. Consume their unmodified distributions in Studio. Keep benchmark instrumentation in the benchmark directory.
