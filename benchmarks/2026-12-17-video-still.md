# Video thumbnails: a screen recording can exceed 1 MiB in one frame

Both 1080p MP4 layouts and the rotated MOV produced a still. The 4K screen
recording kept the plain Play button. It needed **1,585,036 bytes for the first
keyframe alone**. Moving the index or making the output image smaller cannot fit
that compressed sample into a 1,048,576-byte read budget.

In contrast, the first video packet in 55 public uploads from 33 repositories
measured 35 KiB at the median, 138 KiB at p95 and 405 KiB at most. The sample
came from the first 50 merged public PRs with a body found by searching for
`"user-attachments/assets" "screen recording" is:pr is:public is:merged created:>2026-06-01`.
It included 32 MP4, 22 MOV and one WebM. This is a convenience sample and
packet sizes exclude the index and decoder read-ahead.

The Rust loader tried five eligible videos among the first 32 distinct upload
links in a follow-up sample. Both MOVs produced a frame with 196,608 bytes each.
Three MP4s used 65,536 bytes each. Two produced frames and one did not. These
counts include complete ranges retained from the metadata check, not headers
or partial reads. Each attempt took 0.73 to 1.63 seconds including that check.

## What fit

On macOS 27.2.1 (arm64), a standalone Swift 6.4 probe gave `AVURLAsset` an opaque
private URL with external references forbidden. A serial resource loader served
ranges from generated files. No network, player, app window or real PR was involved.
`AVAssetImageGenerator` requested time zero with zero tolerance, applied the track
transform and limited output to 1320 × 720 pixels. The probe retained RGBA frames.

| H.264 input | First video packet (bytes) | Bytes read | Ranges | Result |
|---|---:|---:|---:|---|
| 1080p MP4, index first | 43,551 | 294,912 | 2 | 1280 × 720 |
| 1080p MP4, index last | 43,551 | 196,608 | 2 | 1280 × 720 |
| MOV, index last, 90° rotation | 43,551 | 196,608 | 2 | 405 × 720 |
| 4K scrolling build log, index first | 1,585,036 | 1,048,576 | 6 | No frame |
| Same log re-encoded at 1440p | 1,105,322 | 1,048,576 | 6 | No frame |
| Same log re-encoded at 1080p | 762,038 | 983,040 | 5 | 1280 × 720 |

The first three inputs share a six-second 1920 × 1080, 30 fps `testsrc2` video
with AAC audio. The last two rows are controls. This checks layouts, not the
fraction of GitHub videos that would work. The 1080p log still needed 983,040 of
its 1,017,077 bytes, almost the whole clip.

Counts include the 64 KiB prefix and optional 128 KiB suffix used for duration.
The loader reused those bytes and read up to 224 KiB per additional range, yielding
the delegate queue for 30 ms between chunks so AVFoundation could cancel or seek.
Read-ahead depends on timing. These are source reads, not HTTP measurements.
Four attempts on the 4K input stopped at exactly 4 MiB and skipped a fifth clip.

## Four clips in one process

Five fresh processes per row decoded one clip at a time in table order, changing only
the last clip. The results below are maxima from `/usr/bin/time -l`, in bytes.

| Last clip | Frames kept | RGBA bytes | Peak physical footprint | Peak RSS |
|---|---:|---:|---:|---:|
| 4K | 3 | 8,539,200 | 20,710,096 | 46,514,176 |
| 1440p | 3 | 8,539,200 | 21,037,752 | 46,907,392 |
| 1080p | 4 | 12,225,600 | 27,607,760 | 57,081,856 |

These numbers cover the probe process, not a running PR Marmot window or separate
system services. The loader wrote no video copy. Its isolated temporary directory
was empty after the runs. That observation cannot rule out OS-managed files or
bound AVFoundation's internal allocations.

## What failed and what cancelled

- A truncated MP4 returned no frame. The probe rejected a 4096 × 2160 track before
  image generation. The 3840 × 2160 log passed the 8.3 megapixel check.
- Cancelling the task and asset while leaving a range unanswered took **9.13 s**
  in one stalled decode. Explicitly interrupting the simulated read, finishing the
  outstanding request with an error and refusing subsequent requests brought all
  20 cancellation trials below 75 ms from start. No trial read beyond 64 KiB.
- A separate stalled read hit the five-second watchdog and returned in 5.001 s.
  This standalone probe simulated transport cancellation.

## Reproduce the limiting packet

Run in an empty scratch directory with FFmpeg (9.1 here), ImageMagick 7 and Menlo.
The four panes contain generated text. `ffprobe` measures the encoded sample
independently of AVFoundation. Encoder and font versions can change its size.

```sh
awk 'BEGIN {
    for (i=0; i<100; i++) {
        for (j=0; j<4; j++) {
            n=i+j*132
            printf "%04d  test suite::module_%02d::renders_row_%03d ... ok    %03d ms    %08x     ", n, n%73, n%97, (n*37)%541, n*113431
        }
        print ""
    }
}' > log.txt
magick -background '#202536' -fill '#e6e9ed' -font /System/Library/Fonts/Menlo.ttc \
  -pointsize 20 -size 3840x2700 label:@log.txt -depth 8 log.png
ffmpeg -loop 1 -framerate 30 -i log.png -vf 'crop=3840:2160:0:n*4,format=yuv420p' \
  -t 4 -c:v libx264 -threads 4 -crf 18 -preset veryfast -g 120 -movflags faststart screen.mp4
ffprobe -v error -select_streams v:0 -read_intervals '%+#1' \
  -show_entries packet=pos,size,flags -of compact screen.mp4
```
