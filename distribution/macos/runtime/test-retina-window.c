/* SPDX-License-Identifier: MIT */
#include "retina-window-size.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>

static void check(unsigned w, unsigned h, double scale, double aw, double ah,
                  double expected_w, double expected_h)
{
    GrokosWindowSize size = grokos_window_size(w, h, scale, aw, ah);
    assert(fabs(size.width - expected_w) < 0.001);
    assert(fabs(size.height - expected_h) < 0.001);
    assert(size.width <= aw && size.height <= ah);
    assert(fabs(size.width / size.height - (double)w / h) < 0.001);
}

int main(void)
{
    check(2560, 1600, 2, 2560, 1400, 1280, 800);
    check(2560, 1600, 2, 1280, 752, 1203.2, 752);
    check(2560, 1600, 2, 1000, 900, 1000, 625);
    check(2560, 1600, 1, 1920, 1052, 1683.2, 1052);
    check(1280, 800, 2, 2560, 1400, 640, 400);
    check(2560, 1600, 0, 2560, 1600, 2560, 1600);
    puts("Retina window geometry: 6 checks passed");
    return 0;
}
