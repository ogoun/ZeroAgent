set -eu
unit=zeroagent-relay.service
if [ "$(id -u)" = 0 ]; then
  manager=--system
  folder=/etc/systemd/system
else
  manager=--user
  folder="$HOME/.config/systemd/user"
fi
if [ -e "$folder/$unit" ]; then
  test ! -L "$folder/$unit"
  grep -Fxq "ExecStart=$HOME/ZeroAgent-Relay/bfg relay serve-ui --config $HOME/ZeroAgent-Relay/relay.json" "$folder/$unit"
  systemctl "$manager" disable --now "$unit"
  unlink "$folder/$unit"
  systemctl "$manager" daemon-reload
fi
