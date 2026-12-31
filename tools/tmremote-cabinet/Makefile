CC = x86_64-w64-mingw32-gcc
CFLAGS ?= -O2 -Wall

all: Cabinet.dll

Cabinet.dll: cabinet.c cabinet.def
	$(CC) -shared $(CFLAGS) -o $@ cabinet.c cabinet.def -lkernel32

clean:
	rm -f Cabinet.dll

.PHONY: all clean
