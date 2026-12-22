"""Security or regular updates for installed packages only. Executed using system Python -I."""
import os
import sys
from pathlib import Path


def security(version, distro, codename):
    for origin in version.origins:
        if not origin.trusted:
            continue
        if distro == "debian" and origin.origin == "Debian" and origin.label == "Debian-Security" and origin.codename == codename + "-security":
            return True
        if distro == "ubuntu" and origin.origin == "Ubuntu" and origin.archive == codename + "-security":
            return True
    return False


def targets(cache, apt_pkg, distro, codename, packages=False):
    result = {}
    for pkg in cache:
        if not pkg.is_installed or not pkg.candidate or not pkg.is_upgradable:
            continue
        if packages:
            v = pkg.candidate
            if (v.downloadable and v.policy_priority > 0
                    and any(origin.trusted for origin in v.origins)
                    and apt_pkg.version_compare(v.version, pkg.installed.version) > 0):
                result[pkg.fullname] = v.version
            continue
        for v in pkg.versions:
            if apt_pkg.version_compare(v.version, pkg.installed.version) <= 0:
                break
            if (v.downloadable and v.policy_priority > 0
                    and apt_pkg.version_compare(v.version, pkg.candidate.version) <= 0
                    and security(v, distro, codename)):
                result[pkg.fullname] = v.version
                break
    return result


def perform(dry_run=False, packages=False, check=False):
    data = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    distro = data.get("ID", "").strip('"')
    code = data.get("VERSION_CODENAME", "").strip('"')
    if distro not in ("debian", "ubuntu") or not code:
        raise SystemExit(78)
    if os.geteuid() and not (dry_run or check):
        raise SystemExit(77)
    try:
        import apt
        import apt_pkg
    except ImportError:
        raise SystemExit(78) from None
    if check:
        # Never refresh APT, take the package manager lock or write caches
        # while answering a read-only question.
        apt_pkg.config.set("Dir::Cache::pkgcache", "")
        apt_pkg.config.set("Dir::Cache::srcpkgcache", "")
        cache = apt.Cache(memonly=True)
        if cache.broken_count or cache.dpkg_journal_dirty:
            raise SystemExit(1)
        return len(targets(cache, apt_pkg, distro, code, packages))
    if not dry_run and not apt.Cache().update(raise_on_error=True):
        raise SystemExit(1)
    with apt_pkg.SystemLock():
        cache = apt.Cache()
        if cache.broken_count or cache.dpkg_journal_dirty:
            raise SystemExit(1)
        pending = targets(cache, apt_pkg, distro, code, packages)
        selected = {}
        with cache.actiongroup():
            for name, version in pending.items():
                pkg = cache[name]
                if pkg._pkg.selected_state == apt_pkg.SELSTATE_HOLD:
                    continue
                pkg.candidate = pkg.versions[version]
                pkg.mark_install(auto_fix=False, auto_inst=False, from_user=False)
                selected[name] = version
        # Reject the entire transaction if APT would change any additional package.
        changes = cache.get_changes()
        if (cache.broken_count or any(not p.marked_upgrade or p.marked_delete for p in changes)
                or {p.fullname: p.candidate.version for p in changes} != selected):
            raise SystemExit(1)
        if dry_run:
            return 0, len(pending)
        if selected and not cache.commit(allow_unauthenticated=False):
            raise SystemExit(1)
        after = apt.Cache()
        if after.broken_count or after.dpkg_journal_dirty:
            raise SystemExit(1)
        for name, version in selected.items():
            pkg = after[name]
            if not pkg.is_installed or pkg.installed.version != version:
                raise SystemExit(1)
        return len(selected), len(targets(after, apt_pkg, distro, code, packages))


if __name__ == "__main__":
    # Keep package manager and maintainer script output out of the report.
    with os.fdopen(os.dup(1), "w") as reply:
        os.dup2(2, 1)
        if "--check" in sys.argv[1:]:
            print(perform(packages=True, check=True), file=reply)
            raise SystemExit(0)
        installed, remaining = perform("--dry-run" in sys.argv[1:], "--packages" in sys.argv[1:])
        print(installed, int(Path("/run/reboot-required").exists()), remaining, file=reply)
