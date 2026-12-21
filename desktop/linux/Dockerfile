FROM debian:13-slim
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq && apt-get install -y --no-install-recommends xvfb xauth x11-utils python3-xlib python3-gi python3-pyatspi python3-pil gir1.2-gtk-3.0 at-spi2-core dbus-x11 fonts-dejavu-core libxcomposite1 librsvg2-common shared-mime-info
USER nobody
ENV HOME=/work LANG=C.UTF-8
