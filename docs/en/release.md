# Verify a local ZeroAgent installation

[Documentation](../README.md) · **English** · [Русский](../release.md)

The `scripts/release_bundle.py` scenario works with a folder containing `bfg`, `zero-agent-relay`, `release.json`, and `release.json.sig`. On Windows, both executables have the `.exe` extension. The OpenSSH signature covers two programs at once. It is stored separately from the executables.

Paired x86-64 packages include a second signed distribution in `operator-updates/<platform>/`. The `verify`, `stage` and `update` commands check both bundles against the same key and version. Keep both manifests and signatures. For a standalone installation the agent locates these files in `versions/<version>/` beside the active command. The four-file `fetch` command downloads only the native package.

## Install into a new folder

You need a trusted copy of the scenario, Python 3.11 or later, and the `ssh-keygen` system utility with `-Y verify` support. On Windows it is included with the OpenSSH Client. On Linux, use `/usr/bin/ssh-keygen`. Run the commands from the trusted copy of the sources.

1. Obtain the expected release number and the publisher's public key over an independent trusted channel. If you don't have the key, use the [build from sources](../../README.ru.md#сборка-и-диагностика).
2. Outside the downloaded folder, prepare a file of trusted signers in UTF-8. The single line has the form `zeroagent namespaces="zeroagent-release" ssh-ed25519 ПУБЛИЧНАЯ_ЧАСТЬ_КЛЮЧА`. Replace the last element with the key's public data in Base64. Specify the absolute path to the file.
3. Verify the signature and create a separate version. The `stage` command performs both operations. The example uses a placeholder release number.

```powershell
$version = '0.1.0'
$signers = Join-Path $HOME 'zeroagent.allowed'
$source = Join-Path $HOME 'Downloads/zeroagent'
$versions = Join-Path $HOME '.local/versions'
$null = New-Item -ItemType Directory -Force -Path $versions
python -I -B scripts/release_bundle.py stage $source --version $version --trusted-signers $signers --into (Join-Path $versions $version)
```

To limit the operation to verification, use `verify` instead of `stage` and remove `--into` along with the path. On Linux, pass the same arguments via `python3`. The scenario accepts release numbers made up of three decimal components and native Windows and Linux builds for x86-64 and ARM64.

On success, it prints the expected version, platform, sizes, and SHA-256. The scenario checks the exact file set, the purpose of the signature, and the full manifest. The new folder receives the same verified bytes. An existing folder cannot be replaced. If the write fails, files may remain in the new folder. Use it only after exit code 0. The current installation, journal, settings, and `PATH` are preserved. Before switching, make a [backup copy of the journal](../../README.ru.md#резервная-копия-журнала) and check the new version in a separate profile.

## Download and update the active command

If the publisher provides a direct address of the folder with the four files, specify it in `$url`. In this example, `$source` is the new folder for the download, and the `$version` and `$signers` variables are set above.

```powershell
python -I -B scripts/release_bundle.py fetch $url --version $version --trusted-signers $signers --into $source
```

The download goes over direct HTTPS without authentication or redirects. Paths consisting of ASCII letters, digits, dots, hyphens, underscores, and separators are supported. The size of each program is limited to 256 MiB. The scenario verifies the signature before moving files out of the temporary folder.

Before updating an existing standalone `bfg`, stop the running agent instances. Specify the absolute paths to the known installation, the existing profile, and the project folders. The scenario runs the specified active program to check the journals and create copies. Take it from your own installation. The `--project` parameter can be repeated. A separate backup copy is created for each project with a journal. Make sure all the required projects are listed.

```powershell
$current = (Get-Command bfg.exe -CommandType Application).Source
python -I -B scripts/release_bundle.py update $source --version $version --trusted-signers $signers --current $current --profile $profilePath --project $projectPath
```

If there are pending migrations, a copy error, or an existing folder for the target version, the switch is cancelled. After the signature is verified again, `versions/<version>/` is created next to the command with both programs. It also contains `previous/` with the previous `bfg`. Only the `bfg` command is replaced at the original path. The active relay is handled separately.

After the replacement, `bfg --version` and `bfg doctor --journal` are run for each project. If the version, schema, and journal state are confirmed, a JSON with the schema numbers and the copies appears. In the event of a normal failure, the scenario restores the previous file if no one has replaced it in the meantime. A forced process termination or power loss requires manual verification. Check `bfg --version`, `bfg doctor --journal`, and whether `previous/` is present. If a `.bfg-switch.lock` lock file remains, first make sure the update process has finished. Databases and project files are not rolled back automatically.

## Publisher preparation

Build both programs on the target platform. Verify the version number in the sources and the build architecture. `prepare` records the specified number and the build machine platform. Data is not extracted from the programs. Building for a different architecture is not supported by this method.

```powershell
cargo build --locked --release -p zero-agent --bin bfg
cargo build --locked --release -p zero-agent-relay
python -I -B scripts/release_bundle.py prepare target/release --version $version --into target/distribution
```

After the manifest is verified, the authorized publisher signs it on the signing machine. Here `$key` is the path to the release key, which is stored separately.

```powershell
ssh-keygen -Y sign -f $key -n zeroagent-release target/distribution/release.json
python -I -B scripts/release_bundle.py verify target/distribution --version $version --trusted-signers $signers
```

To support both x86-64 node platforms, point `$linux` and `$windows` at the two signed native packages. Create a new output directory with this command.

```powershell
python -I -B scripts/release_bundle.py pair $linux --windows $windows --version $version --trusted-signers $signers --into target/paired
```

Distribute each folder under `target/paired` in full. An idle Operator accepts only a higher version. Assign a unique version to each release. Distribute replacement public keys through an independent channel and reserve test keys for tests.

## Browser updates from 0.0.3

Starting with 0.0.5 on Windows, bfg checks for a file lock before downloading and again before replacing `bfg.exe`. If the file is in use, press Win+R, run `resmon`, and search for `bfg.exe` under **CPU → Associated Handles**. Save your work in the other application and close it normally. Click the update button again. If the lock appeared after download, the running agent keeps the verified package ready for retry. Versions 0.0.3 and 0.0.4 could show a generic disk space and permissions warning for this problem.

The installation directory must be writable by its owner. On Linux use an owner-controlled directory such as `~/.local/bin`. The update requires both signed x86-64 programs and space for an extra local copy. Preserve the `versions` subdirectory for Operator updates. If startup and automatic rollback both fail, stop the UI, inspect the files and restore the previous executable from `versions/<version>/previous`. Keep your profile and project journals. Check the task history before continuing an interrupted operation.

The update file contains both signed manifests, signatures and executables in a fixed order. It carries no paths or commands. The browser cannot supply a repository or a signing key.

## Publishing a stable GitHub release

1. Bump the workspace and lockfile version. Push the candidate to `release/<version>`. Wait for both **ci** and **Release packages** to pass on exactly the same commit. The Linux job checks Debian 12 and 13. Windows embeds the Linux executable from that run.
2. Download both artifacts from that run and check their SHA-256 digests against the workflow. Review each native manifest, sign it offline and run `pair` as shown above. Keep the private key outside GitHub. Use an independent allowed-signers file containing just the public release key in the single-line format above.
3. Build the two full archives, update file, public key, signers and SHA256SUMS in a new directory. This step uses the authenticated Linux package and its signed Windows companion. It needs no private key.

```powershell
$paired = 'target/paired'
$out = "target/github-$version"
python -I -B scripts/release_bundle.py assets "$paired/linux-x86_64" --version $version --trusted-signers $signers --into $out
if ($LASTEXITCODE) { throw 'Release verification failed' }
Get-Content -LiteralPath "$out/SHA256SUMS"
```

4. Verify the archives and test the upgrade in an isolated profile. Update the download version and checksums in both installation guides. Tag the tested commit as `v<version>`. Attach exactly the six output files to a **draft**. Compare their sizes and digests against the local files, then publish as the latest stable release. A draft, prerelease, old version or release without `ZeroAgent-<version>-update.gz` will not appear in the UI.
5. Test the public release with a previous update-capable installation. Check the same tab, draft, history, executable version and signed Operator packages. If only the update file is needed for testing, use `feed` instead of `assets` and supply a new file name with `--into`.
