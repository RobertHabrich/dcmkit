# JPEG XL files for the tests

Made for this library, with `cjxl`, `djxl` and `jxl_from_tree` of [libjxl](https://github.com/libjxl/libjxl)
0.13.0, by

```sh
python make.py <directory with the tools>
```

from images that the script computes, and from JPEG files of `fuzz/seeds-jpeg/`. No image is of a patient
or from elsewhere. `../jpeg_xl.rs` computes the same images to compare with. The names say the bits of a
sample.

| Files | What they are |
|---|---|
| `gray-*`, `rgb-*` | Lossless, of 24 by 18 pixels; one in a container, one coarse to fine (`-responsive`). |
| `*-xyb` | Lossy, in the color space XYB, at the distance 0.5. |
| `rgb-8-xyb-hidden-frames` | The same, with coarser images of itself before it. |
| `rgb-8-xyb-profile` | The same, with an ICC profile that the script computes. |
| `rgb-8-profile` | Lossless, with the same ICC profile. |
| `rgb-8-600`, `rgb-8-600-xyb-progressive` | 600 by 600 pixels, so several groups: lossless, and lossy in several passes. |
| `signed-*` | Signed samples of 12 bits at the distances 0.1 to 2: a disc of the greatest one, a disc of a negative one stored by the bits, and a slope with negative ones. |
| `dark-12-*` | Dark noise with bright lines at the distances 1 to 3, which the loss takes below 0, and an even image of the same size that it does not. |
| `saturated` | Squares in the eight colors at the corners of RGB, lossy. |
| `jpeg-text*`, `jpeg-white*` | Recompressed JPEG files that `djxl` wrote, of gray patterns on black and of plain white; `-no-way-back` as below. |
| Other `jpeg-*` | The files `dct-*.jpg` of `fuzz/seeds-jpeg/`, recompressed; `-no-way-back` without what it takes to get the file back. |
| `all-unsigned-*`, `all-signed-*` | Every number of 1 to 16 bits, lossless, the signed ones as negative numbers. |
| `range-*`, `negative-rgb` | Numbers that the precision cannot hold, and negative ones in color. |
| `orientation-*` | 3 by 2 pixels from 1 to 6, to be turned or mirrored. |
| `alpha`, `bits-17`, `floating-point`, `two-images` | What is not decoded. |
| `hidden-frames-*` | 3 by 2 pixels after 7 and 8 frames that are not shown. |
| `pixels-*` | Blank images at the limit of 29 million pixels and over it. Only their headers are read. |
| `frame-*` | Blank frames that are not shown, over the limit of pixels for them. |
