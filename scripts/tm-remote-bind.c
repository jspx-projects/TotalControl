/* Rewrite a wildcard bind on the TotalMix Remote port to loopback.
 *
 * Code:
 *   gcc -shared -fPIC -O2 -o tm-remote-bind.so tm-remote-bind.c -ldl
 *   LD_PRELOAD=$PWD/tm-remote-bind.so ...
 *
 * The TotalMix Remote client binds its configured host port locally and also
 * uses that port on the host.  On one machine the daemon and the client
 * cannot both bind the wildcard address.  The daemon binds 127.0.0.2 and the
 * client binds 127.0.0.1; the client's sending socket then has 127.0.0.1 as
 * its source address, so the daemon replies to the socket the client reads.
 *
 * Only a wildcard bind on TOTALMIX_PORT is rewritten.  Everything else is
 * left untouched.
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dlfcn.h>
#include <netinet/in.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>

static int wanted_port(void) {
    const char *text = getenv("TOTALMIX_PORT");
    return text && *text ? atoi(text) : 7010;
}

static in_addr_t local_address(void) {
    const char *text = getenv("TOTALMIX_BIND_ADDR");
    struct in_addr address;
    if (text && inet_aton(text, &address))
        return address.s_addr;
    return htonl(INADDR_LOOPBACK);
}

int bind(int fd, const struct sockaddr *addr, socklen_t len) {
    static int (*real)(int, const struct sockaddr *, socklen_t);
    if (!real)
        real = dlsym(RTLD_NEXT, "bind");

    if (addr && addr->sa_family == AF_INET &&
        len >= sizeof(struct sockaddr_in)) {
        struct sockaddr_in copy;
        memcpy(&copy, addr, sizeof(copy));
        if (copy.sin_port == htons((unsigned short)wanted_port()) &&
            copy.sin_addr.s_addr == htonl(INADDR_ANY)) {
            copy.sin_addr.s_addr = local_address();
            return real(fd, (const struct sockaddr *)&copy, sizeof(copy));
        }
    } else if (addr && addr->sa_family == AF_INET6 &&
               len >= sizeof(struct sockaddr_in6)) {
        struct sockaddr_in6 copy;
        memcpy(&copy, addr, sizeof(copy));
        if (copy.sin6_port == htons((unsigned short)wanted_port()) &&
            memcmp(&copy.sin6_addr, &in6addr_any, sizeof(in6addr_any)) == 0) {
            copy.sin6_addr = in6addr_loopback;
            return real(fd, (const struct sockaddr *)&copy, sizeof(copy));
        }
    }
    return real(fd, addr, len);
}
