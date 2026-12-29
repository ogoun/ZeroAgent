set -eu
umask 077
case "$HOME" in *[!a-zA-Z0-9_./-]*) exit 2;; esac
dir="$HOME/ZeroAgent-Relay"
test ! -L "$dir"
cd "$dir"
unit=zeroagent-relay.service
if [ "$(id -u)" = 0 ]; then
  manager=--system
  folder=/etc/systemd/system
else
  manager=--user
  folder="$HOME/.config/systemd/user"
fi
test "$(systemctl "$manager" show "$unit" -p FragmentPath --value)" = "$folder/$unit"
test ! -L "$folder/$unit"
grep -Fxq "ExecStart=$dir/bfg relay serve-ui --config $dir/relay.json" "$folder/$unit"
for f in bfg bfg.next relay.json; do
  test -f "$f" && test ! -L "$f" || exit 2
done
./bfg.next --version >/dev/null
ln -T bfg bfg.previous
recover() {
  trap - EXIT HUP INT TERM
  if ! test bfg -ef bfg.previous; then
    mv -fT bfg.previous bfg
    systemctl "$manager" restart "$unit"
  else
    unlink bfg.previous
  fi
  exit 1
}
trap recover EXIT HUP INT TERM
mv -fT bfg.next bfg
systemctl "$manager" restart "$unit"
sleep 3
systemctl "$manager" is-active --quiet "$unit"
trap - EXIT HUP INT TERM
unlink bfg.previous
