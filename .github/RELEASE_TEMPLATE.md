**{{channel}} · RSCode {{version}} · VS Code {{upstream}}** · [Full changelog]({{compare}})

{{One sentence about the biggest improvement for someone upgrading.}}

## Highlights

- **{{Feature}}** — {{What you can do now and where to find it.}}
- **{{Fix}}** — {{What used to go wrong and what happens now.}}

## Download

- **macOS** · [Apple silicon]({{assets}}/RSCode-{{version}}-darwin-arm64.zip) · [Intel]({{assets}}/RSCode-{{version}}-darwin-x64.zip)
- **Windows** · [x64 installer]({{assets}}/RSCodeUserSetup-x64-{{version}}.exe) · [ARM64 installer]({{assets}}/RSCodeUserSetup-arm64-{{version}}.exe)
- **Linux** · Debian [x64]({{assets}}/RSCode-{{version}}-linux-x64.deb) / [ARM64]({{assets}}/RSCode-{{version}}-linux-arm64.deb) · RPM [x64]({{assets}}/RSCode-{{version}}-linux-x64.rpm) / [ARM64]({{assets}}/RSCode-{{version}}-linux-arm64.rpm)

[All packages and SHA-256 checksums]({{release}}) · [Verify a Windows download](https://github.com/rokartur/rscode/blob/main/SECURITY.md#verify-a-windows-download)

## Before you update

{{Required actions, known limitations and signing status for this build. Remove this section if empty.}}

## Benchmark

{{chart}}

{{Summarize one improvement and any trade-offs supported by the measurements.}}

<details>
<summary>All measurements and test conditions</summary>

Median of {{runs}} runs after warm-up with `port/tools/bench` on {{machine}}, {{date}}. Build `{{commit}}` opened {{workspace}} with {{cache}} cache. One-minute load {{load}}, memory pressure {{pressure}}.

| Metric | RSCode {{version}} | VS Code {{upstream}} | Zed {{zed}} |
|---|---:|---:|---:|
| First window (s) | | | |
| Ready (s) | | | |
| CPU until ready (s) | | | |
| Idle CPU (% of a core) | | | |
| Quit (s) | | | |
| Peak footprint (MiB) | | | |
| Peak RSS (MiB) | | | |
| Footprint at 90 s (MiB) | | | |
| RSS at 90 s (MiB) | | | |
| Extension host footprint (MiB) | | | - |

</details>

## More changes

### Editor and workbench

- {{Describe a user-visible change and link the issue or PR.}}

### Extensions

- {{Describe the effect on extension users or authors.}}

### Platform fixes

- **{{Platform}}** — {{Describe the fix.}}
