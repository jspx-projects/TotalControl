# SPDX-License-Identifier: GPL-2.0-only
#
# Out-of-tree build of the RME Fireface USB transport driver.
#
#   make                 build against the running kernel
#   make KDIR=/path      build against another kernel tree
#   sudo make install    install into /lib/modules/$(uname -r)/updates
#   make test            host tests of the module's pure logic (no kernel)
#
# This module is a transport core: USB, PCM and the snd-hwdep raw control
# node.  Mixer/device policy lives in TotalControl (userspace).

snd-fireface-uc-y := ff.o ff-hwdep.o ff-midi.o
obj-m += snd-fireface-uc.o

KVER ?= $(shell uname -r)
KDIR ?= /lib/modules/$(KVER)/build

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) modules

install: all
	$(MAKE) -C $(KDIR) M=$(CURDIR) INSTALL_MOD_DIR=updates modules_install
	depmod -a $(KVER)

test:
	$(CC) -std=c11 -Wall -Wextra -Werror -o test/meter-pair-test test/meter-pair-test.c
	./test/meter-pair-test
	$(CC) -std=c11 -Wall -Wextra -Werror -o test/cadence-test test/cadence-test.c
	./test/cadence-test
	$(CC) -std=c11 -Wall -Wextra -Werror -o test/pitch-envelope-test test/pitch-envelope-test.c -lm
	./test/pitch-envelope-test
	$(CC) -std=c11 -Wall -Wextra -Werror -o test/gate-split-test test/gate-split-test.c
	./test/gate-split-test
	$(CC) -std=c11 -Wall -Wextra -Werror -o test/madi-pitch-test test/madi-pitch-test.c
	./test/madi-pitch-test

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
	$(RM) test/meter-pair-test test/cadence-test

.PHONY: all install test clean
