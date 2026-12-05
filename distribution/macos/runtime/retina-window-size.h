/* SPDX-License-Identifier: MIT */
#ifndef GROKOS_RETINA_WINDOW_SIZE_H
#define GROKOS_RETINA_WINDOW_SIZE_H

typedef struct GrokosWindowSize {
    double width;
    double height;
} GrokosWindowSize;

/* Natural backing-pixel size, reduced only when the usable display is smaller. */
static inline GrokosWindowSize grokos_window_size(unsigned width, unsigned height,
                                                  double backing_scale,
                                                  double available_width,
                                                  double available_height)
{
    if (backing_scale <= 0) {
        backing_scale = 1;
    }
    GrokosWindowSize size = {width / backing_scale, height / backing_scale};
    double fit = 1;
    if (size.width > 0 && available_width > 0 && size.width > available_width) {
        fit = available_width / size.width;
    }
    if (size.height > 0 && available_height > 0 &&
        size.height * fit > available_height) {
        fit = available_height / size.height;
    }
    size.width *= fit;
    size.height *= fit;
    return size;
}

#endif
