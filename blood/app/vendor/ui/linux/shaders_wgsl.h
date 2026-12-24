#pragma once

// .inc sources are also dependencies of Blood's native object cache.
static const char ui_shaders_wgsl[] = {
#embed "shaders.wgsl.inc" suffix(,)
    0
};
