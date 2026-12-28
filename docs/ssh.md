# Connect to kui over SSH

Dropbear 2026.95 is off at boot. Start it from Terminal (F3) to give a trusted
public key a shell as `kui` (UID 1000). The [build](../userspace/dropbear-localoptions.h)
disables passwords, PAM, SFTP, agent, X11 and port forwarding. The guest needs
RDRAND and a persistent home volume to keep its identity across boots.

Use a trusted machine. Anyone with shell access can read the same home files as the local account, including the SSH host key.

## Start a VM with port forwarding

For a local QEMU session, use a fresh home disk and an Ed25519 client key.
The example assumes the public half is `~/.ssh/client_key.pub`. Only that
public file goes on the data image. Run the following commands on the host.

```sh
make iso
python3 scripts/make-home.py build/ssh-home.img --mib 8
python3 scripts/make-data.py build/ssh-data.iso --include "$HOME/.ssh/client_key.pub"
qemu-system-x86_64 -cpu max -smp 2 -m 512M \
  -drive file=build/kui.iso,if=none,id=boot,format=raw,media=cdrom,readonly=on \
  -device ide-cd,drive=boot,bus=ide.1,unit=0,bootindex=1 \
  -drive file=build/ssh-data.iso,if=none,id=data,format=raw,media=cdrom,readonly=on \
  -device ide-cd,drive=data,bus=ide.0,unit=0,serial=kui-data \
  -drive file=build/ssh-home.img,if=none,id=home,format=raw \
  -device virtio-blk-pci,drive=home \
  -netdev user,id=nic,restrict=on,hostfwd=tcp:127.0.0.1:2222-:22 \
  -device virtio-net-pci,netdev=nic,disable-legacy=on
```

## Authorize the client key

On a fresh disk, run the following once in kui Terminal. Record the fingerprint
printed by `dropbearkey`. The redirection creates the authorized key list and
will overwrite an existing list.

```sh
mkdir /home/.ssh
chmod 700 /home/.ssh
cat /data/client_key.pub > /home/.ssh/authorized_keys
chmod 600 /home/.ssh/authorized_keys
dropbearkey -t ed25519 -f /home/.ssh/dropbear_ed25519_host_key
sync
```

## Connect from the host

Start the daemon in kui after each boot. Use the guest's actual IPv4 address
if it differs from the QEMU default. Add `-F` for foreground logging.

```sh
dropbear -p 10.0.2.15:22 -r /home/.ssh/dropbear_ed25519_host_key
```

On the host, compare the first connection's fingerprint with the one from
Terminal before accepting it. Use legacy SCP mode for file transfers.

```sh
ssh -i ~/.ssh/client_key -p 2222 kui@127.0.0.1
scp -O -i ~/.ssh/client_key -P 2222 notes.txt kui@127.0.0.1:/home/notes.txt
```

Keep the forward on loopback. Each login has the same access as local
`kui` programs, including access to the mode-0600 host key and the authorized
key list. Protect the home image and its backups. This is a single-user
development system with no privilege separation between logins. The build
uses classical key exchange and current OpenSSH clients may warn about it.
