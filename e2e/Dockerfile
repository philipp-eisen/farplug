# The kernel of this image has a simulated USB port (dummy_hcd) and both parts of USB/IP (vhci-hcd and
# usbip-host).
FROM archlinux:base-20261227.0.654923
RUN pacman -Syu --noconfirm --needed linux qemu-system-x86 virtiofsd chromium python-pyusb python-argcomplete python-requests python-pip usbutils busybox kmod sudo iproute2 \
  && pip install --break-system-packages --no-cache-dir virtme-ng \
  && pacman -Scc --noconfirm
# The test device must be free, so the kernel's own driver for it must not load. The system reads this
# file only at the start and then every few seconds.
RUN echo "blacklist usbtest" > /etc/modprobe.d/usbtest.conf
