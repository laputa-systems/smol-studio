# App size on Apple Silicon

We measured disk space allocated to each macOS app bundle on the M4 Max. Studio includes its engine, CLI, Docker tools, and guest templates. VM disks, container images, volumes, caches, and any helpers installed outside the app bundle are outside this measurement.

| App | Version | Bundle size |
| --- | --- | ---: |
| Smol Studio | 1.0.0 | 347 MiB |
| Docker Desktop | 4.56.0 | 2,219 MiB |
| OrbStack | 2.2.5 | 702 MiB |

On the M1 mini, Studio and OrbStack occupied the same space as on the M4 Max. Docker Desktop 4.99.0 occupied 2,136 MiB, so Studio’s bundle used 84% less space there too. [M1 size measurements](../tests/benchmarks/bundle-size/m1-mini.tsv)

Studio’s compressed ZIP was 150,279,505 bytes (143 MiB). The three-way comparison uses the expanded bundles. The exact allocation can vary by filesystem. [Recorded KiB](../tests/benchmarks/bundle-size/m4-max.tsv)

## Reproduce

On macOS, pass the paths to the installed apps or unpacked bundles. The script reads the version from each bundle and measures allocated space with `du -sk`. Divide KiB by 1,024 to get MiB.

```sh
bash tests/benchmarks/bundle-size/measure.sh "/Applications/Smol Studio.app" /Applications/Docker.app /Applications/OrbStack.app
```
