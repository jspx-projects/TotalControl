#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

/*
 * Diagnostic LD_PRELOAD shim for TotalMix Remote under Wine.
 *
 * It logs TCP and UDP traffic to/from the TotalMix host:
 *   - socket(), bind(), connect()
 *   - send(), sendto(), sendmsg()
 *   - recv(), recvfrom(), recvmsg()
 *
 * Each line starts with an epoch timestamp in seconds and microseconds.
 * The first 4096 payload bytes are logged, so a 2080-byte state delta fits.
 * This is intentionally more general than udp-trace.c: it catches a UDP
 * handshake on an unexpected port and the HTTP requests sent over TCP.
 *
 * Build:
 *   gcc -shared -fPIC -O2 -o trace-net.so trace-net.c -ldl
 *
 * Redirect the TCP control connection:
 *   TM_REDIRECT_TCP_PORT=7109 moves a TCP connect to port 7009 to
 *   127.0.0.1:7109, so a local proxy can capture the HTTP bytes.  UDP is
 *   untouched and keeps using the real host.
 *
 * Run:
 *   LD_PRELOAD=$PWD/trace-net.so ./launch-totalmix-remote.sh
 */

static char target_ip[64];
static const char *log_path;

static int logfd = -1;

static ssize_t (*real_socket)(int, int, int);
static int (*real_bind)(int, const struct sockaddr *, socklen_t);
static int (*real_getsockname)(int, struct sockaddr *, socklen_t *);
static int (*real_connect)(int, const struct sockaddr *, socklen_t);
static ssize_t (*real_send)(int, const void *, size_t, int);
static ssize_t (*real_sendto)(int, const void *, size_t, int, const struct sockaddr *, socklen_t);
static ssize_t (*real_sendmsg)(int, const struct msghdr *, int);
static ssize_t (*real_recv)(int, void *, size_t, int);
static ssize_t (*real_recvfrom)(int, void *, size_t, int, struct sockaddr *, socklen_t *);
static ssize_t (*real_recvmsg)(int, struct msghdr *, int);

static void init(void) {
    if (logfd < 0) {
        const char *host = getenv("TM_TRACE_HOST");
        log_path = getenv("TM_TRACE_LOG");
        if (!log_path) log_path = "/tmp/tmremote.log";
        if (host) snprintf(target_ip, sizeof(target_ip), "%s", host);
        logfd = open(log_path, O_WRONLY | O_CREAT | O_APPEND, 0644);
    }
    if (!real_socket) real_socket = dlsym(RTLD_NEXT, "socket");
    if (!real_bind) real_bind = dlsym(RTLD_NEXT, "bind");
    if (!real_getsockname) real_getsockname = dlsym(RTLD_NEXT, "getsockname");
    if (!real_connect) real_connect = dlsym(RTLD_NEXT, "connect");
    if (!real_send) real_send = dlsym(RTLD_NEXT, "send");
    if (!real_sendto) real_sendto = dlsym(RTLD_NEXT, "sendto");
    if (!real_sendmsg) real_sendmsg = dlsym(RTLD_NEXT, "sendmsg");
    if (!real_recv) real_recv = dlsym(RTLD_NEXT, "recv");
    if (!real_recvfrom) real_recvfrom = dlsym(RTLD_NEXT, "recvfrom");
    if (!real_recvmsg) real_recvmsg = dlsym(RTLD_NEXT, "recvmsg");
}

static int is_target(const struct sockaddr *sa, socklen_t len) {
    if (!sa || len < sizeof(struct sockaddr_in) || sa->sa_family != AF_INET) return 0;
    const struct sockaddr_in *in = (const struct sockaddr_in *)sa;
    char buf[INET_ADDRSTRLEN];
    if (!inet_ntop(AF_INET, &in->sin_addr, buf, sizeof(buf))) return 0;
    return target_ip[0] && strcmp(buf, target_ip) == 0;
}

static int local_port(int fd) {
    struct sockaddr_storage ss;
    socklen_t sl = sizeof(ss);
    if (getsockname(fd, (struct sockaddr *)&ss, &sl) != 0) return 0;
    if (ss.ss_family != AF_INET) return 0;
    return ntohs(((struct sockaddr_in *)&ss)->sin_port);
}

static int peer_port(int fd) {
    struct sockaddr_storage ss;
    socklen_t sl = sizeof(ss);
    if (getpeername(fd, (struct sockaddr *)&ss, &sl) != 0) return 0;
    if (ss.ss_family != AF_INET) return 0;
    return ntohs(((struct sockaddr_in *)&ss)->sin_port);
}

static int socket_type(int fd) {
    int type = 0;
    socklen_t sl = sizeof(type);
    if (getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &sl) != 0) return 0;
    return type;
}

static void logmsg(const char *fmt, ...);

static size_t msglen(const struct msghdr *msg) {
    size_t total = 0;
    if (msg)
        for (size_t i = 0; i < msg->msg_iovlen; i++) total += msg->msg_iov[i].iov_len;
    return total;
}

static void note_udp_recv(int fd, ssize_t got);

static void note_udp_send(int fd, size_t len) {
    if (socket_type(fd) == SOCK_DGRAM)
        logmsg("UDPSEND fd=%d len=%zu\n", fd, len);
}

/// The destination port the client is expected to use.
static unsigned short redirect_from_port(void) {
    const char *env = getenv("TM_REDIRECT_FROM_PORT");
    return (unsigned short)(env ? atoi(env) : 7009);
}

/// Move the address unless the caller keeps the peer address.
static void redirect_address(struct sockaddr_in *target) {
    const char *keep = getenv("TM_REDIRECT_KEEP_IP");
    if (keep && atoi(keep)) return;
    target->sin_addr.s_addr = htonl(INADDR_LOOPBACK);
}

static const struct sockaddr *redirect_udp(int fd, const struct sockaddr *dest,
                                           socklen_t alen,
                                           struct sockaddr_in *local,
                                           socklen_t *local_len) {
    const char *env = getenv("TM_REDIRECT_UDP_PORT");
    if (!env || !dest || alen < sizeof(struct sockaddr_in)) return dest;
    if (dest->sa_family != AF_INET) return dest;
    if (ntohs(((const struct sockaddr_in *)dest)->sin_port) != redirect_from_port())
        return dest;
    if (socket_type(fd) != SOCK_DGRAM) return dest;
    *local = *(const struct sockaddr_in *)dest;
    redirect_address(local);
    local->sin_port = htons((unsigned short)atoi(env));
    *local_len = sizeof(*local);
    return (const struct sockaddr *)local;
}

static void logmsg(const char *fmt, ...) {
    init();
    if (logfd < 0) return;
    char msg[16400];
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    int n = snprintf(msg, sizeof(msg), "%lld.%06ld ",
                     (long long)ts.tv_sec, ts.tv_nsec / 1000);
    if (n < 0) return;
    va_list ap;
    va_start(ap, fmt);
    int m = vsnprintf(msg + n, sizeof(msg) - (size_t)n, fmt, ap);
    va_end(ap);
    if (m > 0) {
        size_t total = (size_t)n + (size_t)m;
        if (total >= sizeof(msg)) total = sizeof(msg) - 1;
        write(logfd, msg, total);
    }
}

static void log_packet(const char *dir, int fd, const struct sockaddr *sa,
                       const void *buf, size_t len) {
    if (!buf || len == 0) return;
    char addr[INET_ADDRSTRLEN] = "?";
    int port = 0;
    if (sa && sa->sa_family == AF_INET) {
        const struct sockaddr_in *in = (const struct sockaddr_in *)sa;
        inet_ntop(AF_INET, &in->sin_addr, addr, sizeof(addr));
        port = ntohs(in->sin_port);
    }
    const char *type = socket_type(fd) == SOCK_DGRAM ? "udp" : "tcp";
    size_t show = len < 4096 ? len : 4096;
    static char hex[8193];
    static const char hd[] = "0123456789abcdef";
    for (size_t i = 0; i < show; i++) {
        unsigned char c = ((const unsigned char *)buf)[i];
        hex[i * 2] = hd[c >> 4];
        hex[i * 2 + 1] = hd[c & 15];
    }
    hex[show * 2] = 0;
    logmsg("%s fd=%d %s %s:%d len=%zu hex=%s\n", dir, fd, type, addr, port, len, hex);
}

int socket(int domain, int type, int protocol) {
    init();
    int fd = real_socket(domain, type, protocol);
    if (domain == AF_INET && fd >= 0)
        logmsg("socket fd=%d type=%d protocol=%d\n", fd, type, protocol);
    return fd;
}

int getsockname(int fd, struct sockaddr *addr, socklen_t *len) {
    init();
    int r = real_getsockname(fd, addr, len);
    const char *remap = getenv("TM_BIND_REMAP");
    if (r == 0 && remap && addr && addr->sa_family == AF_INET && len &&
        *len >= sizeof(struct sockaddr_in)) {
        unsigned from = 0, to = 0;
        if (sscanf(remap, "%u:%u", &from, &to) == 2 &&
            ntohs(((struct sockaddr_in *)addr)->sin_port) == to) {
            ((struct sockaddr_in *)addr)->sin_port = htons((unsigned short)from);
            logmsg("getsockname spoof %u -> %u\n", to, from);
        }
    }
    return r;
}

int bind(int fd, const struct sockaddr *addr, socklen_t len) {
    init();
    const struct sockaddr *use = addr;
    struct sockaddr_in local;
    // TM_BIND_REMAP=7010:17010 moves the client's own listen port, so a
    // server on the same host can keep the configured port.  The client's
    // datagrams still go to the configured destination.
    const char *remap = getenv("TM_BIND_REMAP");
    if (remap && addr && addr->sa_family == AF_INET &&
        len >= sizeof(struct sockaddr_in)) {
        unsigned from = 0, to = 0;
        if (sscanf(remap, "%u:%u", &from, &to) == 2 &&
            ntohs(((const struct sockaddr_in *)addr)->sin_port) == from) {
            local = *(const struct sockaddr_in *)addr;
            local.sin_port = htons((unsigned short)to);
            use = (const struct sockaddr *)&local;
            logmsg("bind remap fd=%d %u -> %u\n", fd, from, to);
        }
    }
    int r = real_bind(fd, use, len);
    if (is_target(addr, len) || (addr && addr->sa_family == AF_INET))
        logmsg("bind fd=%d r=%d errno=%d port=%d\n", fd, r, errno,
             use && use->sa_family == AF_INET ? ntohs(((const struct sockaddr_in *)use)->sin_port) : 0);
    return r;
}

int connect(int fd, const struct sockaddr *addr, socklen_t len) {
    init();
    const struct sockaddr *use = addr;
    socklen_t use_len = len;
    struct sockaddr_in local;
    socklen_t local_len = 0;
    int type = socket_type(fd);
    if (type == SOCK_DGRAM) {
        use = redirect_udp(fd, addr, len, &local, &local_len);
        if (use != addr) use_len = local_len;
    } else if (type == SOCK_STREAM && addr && addr->sa_family == AF_INET &&
               len >= sizeof(struct sockaddr_in) &&
               ntohs(((const struct sockaddr_in *)addr)->sin_port) == redirect_from_port()) {
        const char *port_env = getenv("TM_REDIRECT_TCP_PORT");
        if (port_env) {
            local = *(const struct sockaddr_in *)addr;
            redirect_address(&local);
            local.sin_port = htons((unsigned short)atoi(port_env));
            use = (const struct sockaddr *)&local;
            use_len = sizeof(local);
        }
    }
    int r = real_connect(fd, use, use_len);
    if (is_target(addr, len) || local_port(fd) == 7009)
        logmsg("connect fd=%d r=%d errno=%d port=%d -> port=%d\n", fd, r, errno,
             addr && addr->sa_family == AF_INET ? ntohs(((const struct sockaddr_in *)addr)->sin_port) : 0,
             use && use->sa_family == AF_INET ? ntohs(((const struct sockaddr_in *)use)->sin_port) : 0);
    return r;
}

ssize_t send(int fd, const void *buf, size_t len, int flags) {
    init();
    note_udp_send(fd, len);
    ssize_t r = real_send(fd, buf, len, flags);
    struct sockaddr_storage ss;
    memset(&ss, 0, sizeof(ss));
    socklen_t sl = sizeof(ss);
    if (getpeername(fd, (struct sockaddr *)&ss, &sl) == 0 && is_target((struct sockaddr *)&ss, sl))
        log_packet("SEND", fd, (struct sockaddr *)&ss, buf, len);
    else if (local_port(fd) == 7009)
        log_packet("SEND-local", fd, (struct sockaddr *)&ss, buf, len);
    if (r < 0) logmsg("SEND fd=%d failed r=%zd errno=%d\n", fd, r, errno);
    return r;
}

ssize_t sendto(int fd, const void *buf, size_t len, int flags,
               const struct sockaddr *dest, socklen_t alen) {
    init();
    note_udp_send(fd, len);
    struct sockaddr_in local;
    socklen_t local_len = 0;
    const struct sockaddr *use = redirect_udp(fd, dest, alen, &local, &local_len);
    ssize_t r = real_sendto(fd, buf, len, flags, use,
                            use == dest ? alen : local_len);
    log_packet("SENDTO", fd, use, buf, len);
    if (r < 0) logmsg("SENDTO fd=%d failed r=%zd errno=%d\n", fd, r, errno);
    return r;
}

ssize_t sendmsg(int fd, const struct msghdr *msg, int flags) {
    init();
    note_udp_send(fd, msglen(msg));
    struct msghdr copy;
    const struct msghdr *use = msg;
    struct sockaddr_in local;
    socklen_t local_len = 0;
    if (msg) {
        const struct sockaddr *dest = (const struct sockaddr *)msg->msg_name;
        const struct sockaddr *moved =
            redirect_udp(fd, dest, msg->msg_namelen, &local, &local_len);
        if (moved != dest) {
            copy = *msg;
            copy.msg_name = (void *)moved;
            copy.msg_namelen = local_len;
            use = &copy;
        }
    }
    ssize_t r = real_sendmsg(fd, use, flags);
    if (msg) {
        size_t total = 0;
        for (size_t i = 0; i < msg->msg_iovlen; i++) total += msg->msg_iov[i].iov_len;
        log_packet("SENDMSG", fd, (const struct sockaddr *)use->msg_name,
                   msg->msg_iovlen ? msg->msg_iov[0].iov_base : NULL,
                   msg->msg_iovlen ? msg->msg_iov[0].iov_len : total);
    }
    if (r < 0) logmsg("SENDMSG fd=%d failed r=%zd errno=%d\n", fd, r, errno);
    return r;
}

ssize_t recv(int fd, void *buf, size_t len, int flags) {
    init();
    ssize_t r = real_recv(fd, buf, len, flags);
    note_udp_recv(fd, r);
    struct sockaddr_storage ss;
    memset(&ss, 0, sizeof(ss));
    socklen_t sl = sizeof(ss);
    if (r > 0 && getpeername(fd, (struct sockaddr *)&ss, &sl) == 0 &&
        is_target((struct sockaddr *)&ss, sl))
        log_packet("RECV", fd, (struct sockaddr *)&ss, buf, (size_t)r);
    else if (r > 0 && local_port(fd) == 7009)
        log_packet("RECV-local", fd, (struct sockaddr *)&ss, buf, (size_t)r);
    return r;
}

ssize_t recvfrom(int fd, void *buf, size_t len, int flags,
                 struct sockaddr *src, socklen_t *alen) {
    init();
    ssize_t r = real_recvfrom(fd, buf, len, flags, src, alen);
    note_udp_recv(fd, r);
    if (r > 0 && src && alen && *alen >= sizeof(struct sockaddr_in) &&
        src->sa_family == AF_INET && socket_type(fd) == SOCK_DGRAM) {
        const struct sockaddr_in *in = (const struct sockaddr_in *)src;
        char text[INET_ADDRSTRLEN];
        inet_ntop(AF_INET, &in->sin_addr, text, sizeof(text));
        logmsg("UDPFROM fd=%d %s:%d\n", fd, text, ntohs(in->sin_port));
    }
    if (r > 0 && src && alen && is_target(src, *alen))
        log_packet("RECVFROM", fd, src, buf, (size_t)r);
    return r;
}

static void note_udp_recv(int fd, ssize_t got) {
    if (got > 0 && socket_type(fd) == SOCK_DGRAM)
        logmsg("UDPRECV fd=%d len=%zd\n", fd, got);
}

ssize_t recvmsg(int fd, struct msghdr *msg, int flags) {
    init();
    ssize_t r = real_recvmsg(fd, msg, flags);
    note_udp_recv(fd, r);
    if (r > 0 && msg && is_target((const struct sockaddr *)msg->msg_name, msg->msg_namelen))
        log_packet("RECVMSG", fd, (const struct sockaddr *)msg->msg_name,
                   msg->msg_iovlen ? msg->msg_iov[0].iov_base : NULL,
                   msg->msg_iovlen ? (size_t)r : 0);
    return r;
}
