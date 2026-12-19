/* kui SSH server build configuration. The Dropbear Makefile picks this up
   as ./localoptions.h in the build directory; see default_options.h. */

/* Public-key authentication only. kui has no password database, PAM,
   or any fallback path into a shell. */
#define DROPBEAR_SVR_PASSWORD_AUTH 0
#define DROPBEAR_SVR_PAM_AUTH 0
#define DROPBEAR_SVR_PUBKEY_AUTH 1

/* kui has no fexecve(); per-connection re-exec cannot work. */
#define DROPBEAR_REEXEC 0

/* Server only: no client, agent or forwarding endpoints inside kui. */
#define INETD_MODE 0
#define DROPBEAR_SVR_AGENTFWD 0
#define DROPBEAR_CLI_AGENTFWD 0
#define DROPBEAR_SVR_LOCALTCPFWD 0
#define DROPBEAR_SVR_REMOTETCPFWD 0
#define DROPBEAR_CLI_LOCALTCPFWD 0
#define DROPBEAR_CLI_REMOTETCPFWD 0
#define DROPBEAR_SVR_LOCALSTREAMFWD 0
#define DROPBEAR_SVR_REMOTESTREAMFWD 0
#define DROPBEAR_CLI_PROXYCMD 0
#define DROPBEAR_CLI_NETCAT 0
#define DROPBEAR_X11FWD 0
#define DROPBEAR_SFTPSERVER 0

/* Modern primitives only. */
#define DROPBEAR_SK_KEYS 0
#define DROPBEAR_DH_GROUP14_SHA1 0
#define DROPBEAR_DH_GROUP1 0
#define DROPBEAR_DH_GROUP16 0
#define DROPBEAR_ENABLE_CBC_MODE 0
#define DROPBEAR_ENABLE_GCM_MODE 0
#define DROPBEAR_3DES 0
#define DROPBEAR_DSS 0
#define DROPBEAR_RSA_SHA1 0
#define DROPBEAR_SHA1_HMAC 0
#define DROPBEAR_SHA1_96_HMAC 0
#define DROPBEAR_SNTRUP761 0
#define DROPBEAR_MLKEM768 0
#define DROPBEAR_ECDH 1
#define DROPBEAR_ECDSA 1
#define DROPBEAR_ED25519 1
#define DROPBEAR_RSA 1
#define DROPBEAR_CURVE25519 1
#define DROPBEAR_CHACHA20POLY1305 1
#define DROPBEAR_AES128 1
#define DROPBEAR_AES256 1
#define DROPBEAR_USER_ALGO_LIST 0

/* Host keys live on the persistent /home volume, mode 0600. */
#define DSS_PRIV_FILENAME "/home/.ssh/dropbear_dss_host_key"
#define RSA_PRIV_FILENAME "/home/.ssh/dropbear_rsa_host_key"
#define ECDSA_PRIV_FILENAME "/home/.ssh/dropbear_ecdsa_host_key"
#define ED25519_PRIV_FILENAME "/home/.ssh/dropbear_ed25519_host_key"

/* -R creates missing host keys on demand; setup uses dropbearkey. */
#define DROPBEAR_DELAY_HOSTKEY 1

#define DO_MOTD 0
#define LOG_COMMANDS 0
#define DROPBEAR_CLI_PASSWORD_AUTH 0
#define DROPBEAR_USE_PASSWORD_ENV 0
#define DROPBEAR_CLI_COMPRESSION 0
#define DEFAULT_PATH "/bin:/home/bin"
#define DEFAULT_ROOT_PATH "/bin:/home/bin"
