/* Resolve IPv4 stream destinations using the same musl API as fetch. */
#include <arpa/inet.h>
#include <netdb.h>
#include <stdio.h>

int main(int argc, char **argv) {
    if (argc != 2) {
        fputs("usage: resolve name\n", stderr);
        return 2;
    }
    struct addrinfo hints = {.ai_family = AF_INET, .ai_socktype = SOCK_STREAM}, *list;
    int status = getaddrinfo(argv[1], NULL, &hints, &list);
    if (status) {
        fprintf(stderr, "resolve: %s\n", gai_strerror(status));
        return 1;
    }
    for (struct addrinfo *p = list; p; p = p->ai_next) {
        char text[INET_ADDRSTRLEN];
        struct sockaddr_in *addr = (struct sockaddr_in *)p->ai_addr;
        if (inet_ntop(AF_INET, &addr->sin_addr, text, sizeof text)) puts(text);
    }
    freeaddrinfo(list);
    return 0;
}
