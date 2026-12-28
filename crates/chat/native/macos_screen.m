// Native macOS ScreenCaptureKit screen & per-application audio capture bridge for Streuen.
//
// Supports enumerating displays (whole monitors) and running applications with visible windows,
// capturing aspect-ratio-preserving RGB24 frames, and capturing isolated per-application audio
// (macOS 13.0+) via SCContentFilter + SCStream.
//
// Compiled only on macOS native targets via `crates/chat/build.rs`.

#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// Screen Recording permission check (1 = Authorized, 0 = Denied/NotGranted).
int32_t streuen_macos_screen_permission_status(void) {
    @autoreleasepool {
        return CGPreflightScreenCaptureAccess() ? 1 : 0;
    }
}

// Prompt user for macOS Screen Recording permission if not yet granted.
int32_t streuen_macos_request_screen_permission(void) {
    @autoreleasepool {
        return CGRequestScreenCaptureAccess() ? 1 : 0;
    }
}

static NSString *streuen_sanitize_field(NSString *s) {
    if (!s) return @"";
    NSString *clean = [s stringByReplacingOccurrencesOfString:@"\t" withString:@" "];
    clean = [clean stringByReplacingOccurrencesOfString:@"\n" withString:@" "];
    clean = [clean stringByReplacingOccurrencesOfString:@"\r" withString:@" "];
    return clean;
}

static SCShareableContent *streuen_fetch_shareable_content(NSError **out_error) {
    if (@available(macOS 12.3, *)) {
        __block SCShareableContent *result = nil;
        __block NSError *fetchErr = nil;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [SCShareableContent getShareableContentExcludingDesktopWindows:YES
                                                   onScreenWindowsOnly:YES
                                                     completionHandler:^(SCShareableContent *content, NSError *error) {
            result = content;
            fetchErr = error;
            dispatch_semaphore_signal(sem);
        }];
        dispatch_time_t timeout = dispatch_time(DISPATCH_TIME_NOW, (int64_t)4000 * NSEC_PER_MSEC);
        if (dispatch_semaphore_wait(sem, timeout) != 0) {
            if (out_error) {
                *out_error = [NSError errorWithDomain:@"com.streuen.screen"
                                                 code:-1
                                             userInfo:@{NSLocalizedDescriptionKey: @"timed out listing screen sources"}];
            }
            return nil;
        }
        if (out_error) *out_error = fetchErr;
        return result;
    }
    if (out_error) {
        *out_error = [NSError errorWithDomain:@"com.streuen.screen"
                                         code:-2
                                     userInfo:@{NSLocalizedDescriptionKey: @"ScreenCaptureKit requires macOS 12.3 or newer"}];
    }
    return nil;
}

// Lists displays and visible running applications as tab-separated lines:
//   DISPLAY\t<displayID>\t<width>\t<height>\t<isPrimary:0|1>\t<label>\n
//   APP\t<pid>\t<bundleID>\t<appName>\t<windowTitle>\t<supportsAudio:0|1>\n
// Caller must free returned string via `streuen_macos_free_string`.
char *streuen_macos_list_screen_sources(char *err_buf, size_t err_buf_len) {
    @autoreleasepool {
        if (err_buf && err_buf_len > 0) err_buf[0] = '\0';

        if (!CGPreflightScreenCaptureAccess()) {
            if (err_buf && err_buf_len > 0) {
                snprintf(
                    err_buf,
                    err_buf_len,
                    "Screen Recording permission required (System Settings -> Privacy & Security -> Screen & System Audio Recording)"
                );
            }
            return NULL;
        }

        NSError *error = nil;
        SCShareableContent *content = streuen_fetch_shareable_content(&error);
        if (!content) {
            if (err_buf && err_buf_len > 0) {
                const char *msg = error ? [[error localizedDescription] UTF8String] : "unable to list screen sources";
                snprintf(err_buf, err_buf_len, "%s", msg ? msg : "unable to list screen sources");
            }
            return NULL;
        }

        NSMutableString *out = [NSMutableString string];
        CGDirectDisplayID mainDisplayId = CGMainDisplayID();
        NSUInteger displayIndex = 0;

        for (SCDisplay *disp in content.displays) {
            displayIndex += 1;
            int isPrimary = (disp.displayID == mainDisplayId) ? 1 : 0;
            NSString *label = isPrimary
                ? [NSString stringWithFormat:@"Display %lu (Primary, %ldx%ld)", (unsigned long)displayIndex, (long)disp.width, (long)disp.height]
                : [NSString stringWithFormat:@"Display %lu (%ldx%ld)", (unsigned long)displayIndex, (long)disp.width, (long)disp.height];
            [out appendFormat:@"DISPLAY\t%u\t%ld\t%ld\t%d\t%@\n",
                (unsigned int)disp.displayID,
                (long)disp.width,
                (long)disp.height,
                isPrimary,
                streuen_sanitize_field(label)];
        }

        int supportsAppAudio = 0;
        if (@available(macOS 13.0, *)) {
            supportsAppAudio = 1;
        }

        pid_t myPid = [[NSProcessInfo processInfo] processIdentifier];
        NSMutableDictionary<NSNumber *, NSString *> *pidToTitle = [NSMutableDictionary dictionary];
        NSMutableDictionary<NSNumber *, SCRunningApplication *> *pidToApp = [NSMutableDictionary dictionary];

        for (SCWindow *win in content.windows) {
            if (win.windowLayer != 0) continue;
            if (win.frame.size.width < 40.0 || win.frame.size.height < 40.0) continue;
            SCRunningApplication *app = win.owningApplication;
            if (!app) continue;
            if (app.processID == myPid) continue;
            NSString *appName = app.applicationName;
            if (!appName || appName.length == 0) continue;

            NSNumber *pidKey = @(app.processID);
            if (!pidToApp[pidKey]) {
                pidToApp[pidKey] = app;
            }
            if (!pidToTitle[pidKey] && win.title && win.title.length > 0) {
                pidToTitle[pidKey] = win.title;
            }
        }

        NSArray<SCRunningApplication *> *apps = [[pidToApp allValues]
            sortedArrayUsingComparator:^NSComparisonResult(SCRunningApplication *a, SCRunningApplication *b) {
                return [a.applicationName localizedCaseInsensitiveCompare:b.applicationName];
            }];

        for (SCRunningApplication *app in apps) {
            NSNumber *pidKey = @(app.processID);
            NSString *bundle = streuen_sanitize_field(app.bundleIdentifier ?: @"");
            NSString *name = streuen_sanitize_field(app.applicationName ?: @"Application");
            NSString *title = streuen_sanitize_field(pidToTitle[pidKey] ?: @"");
            [out appendFormat:@"APP\t%d\t%@\t%@\t%@\t%d\n",
                (int)app.processID,
                bundle,
                name,
                title,
                supportsAppAudio];
        }

        const char *utf8 = [out UTF8String];
        if (!utf8) return NULL;
        return strdup(utf8);
    }
}

// ============================================================================
// Live SCStream Screen + Optional Per-Application Audio Capture Handle
// ============================================================================

#define STREUEN_SCREEN_AUDIO_RING_CAP (48000 * 2) // 2 seconds of mono float32 PCM

API_AVAILABLE(macos(12.3))
@interface StreuenScreenDelegate : NSObject <SCStreamOutput, SCStreamDelegate>
@property (nonatomic, assign) uint16_t maxWidth;
@property (nonatomic, assign) uint16_t maxHeight;
@property (nonatomic, assign) uint16_t frameWidth;
@property (nonatomic, assign) uint16_t frameHeight;
@property (nonatomic, assign) uint8_t *frameBuf;
@property (nonatomic, assign) size_t frameBufCap;
@property (nonatomic, assign) uint64_t frameSeq;

@property (nonatomic, assign) float *audioRing;
@property (nonatomic, assign) size_t audioReadPos;
@property (nonatomic, assign) size_t audioWritePos;
@property (nonatomic, assign) size_t audioCount;
@property (nonatomic, assign) uint32_t audioSampleRate;

@property (nonatomic, assign) BOOL streamEnded;
@property (nonatomic, copy) NSString *endedReason;
@property (nonatomic, strong) NSLock *lock;
@end

API_AVAILABLE(macos(12.3))
@implementation StreuenScreenDelegate

- (instancetype)initWithMaxWidth:(uint16_t)mw maxHeight:(uint16_t)mh {
    self = [super init];
    if (self) {
        _maxWidth = mw;
        _maxHeight = mh;
        _frameWidth = 0;
        _frameHeight = 0;
        _frameBuf = NULL;
        _frameBufCap = 0;
        _frameSeq = 0;
        _audioRing = (float *)calloc(STREUEN_SCREEN_AUDIO_RING_CAP, sizeof(float));
        _audioReadPos = 0;
        _audioWritePos = 0;
        _audioCount = 0;
        _audioSampleRate = 48000;
        _streamEnded = NO;
        _endedReason = nil;
        _lock = [[NSLock alloc] init];
    }
    return self;
}

- (void)dealloc {
    if (_frameBuf) {
        free(_frameBuf);
        _frameBuf = NULL;
    }
    if (_audioRing) {
        free(_audioRing);
        _audioRing = NULL;
    }
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    [self.lock lock];
    _streamEnded = YES;
    _endedReason = error ? [error localizedDescription] : @"Screen share stopped";
    [self.lock unlock];
}

- (void)stream:(SCStream *)stream
didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
        ofType:(SCStreamOutputType)type {
    (void)stream;
    if (!CMSampleBufferIsValid(sampleBuffer)) return;

    if (type == SCStreamOutputTypeScreen) {
        [self handleVideoSampleBuffer:sampleBuffer];
        return;
    }

    if (@available(macOS 13.0, *)) {
        if (type == SCStreamOutputTypeAudio) {
            [self handleAudioSampleBuffer:sampleBuffer];
        }
    }
}

- (void)handleVideoSampleBuffer:(CMSampleBufferRef)sampleBuffer {
    CVImageBufferRef imageBuffer = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!imageBuffer) return;

    if (CVPixelBufferLockBaseAddress(imageBuffer, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        return;
    }

    size_t srcW = CVPixelBufferGetWidth(imageBuffer);
    size_t srcH = CVPixelBufferGetHeight(imageBuffer);
    size_t bytesPerRow = CVPixelBufferGetBytesPerRow(imageBuffer);
    const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(imageBuffer);

    if (base && srcW > 0 && srcH > 0) {
        [self.lock lock];
        uint16_t maxW = _maxWidth > 0 ? _maxWidth : 1280;
        uint16_t maxH = _maxHeight > 0 ? _maxHeight : 720;

        // Compute exact aspect-ratio-preserving fit dimensions (zero cropping).
        double scale = 1.0;
        if ((double)srcW > (double)maxW || (double)srcH > (double)maxH) {
            double sx = (double)maxW / (double)srcW;
            double sy = (double)maxH / (double)srcH;
            scale = sx < sy ? sx : sy;
        }
        size_t dstW = (size_t)((double)srcW * scale + 0.5);
        size_t dstH = (size_t)((double)srcH * scale + 0.5);
        if (dstW < 8) dstW = 8;
        if (dstH < 8) dstH = 8;
        if (dstW > maxW) dstW = maxW;
        if (dstH > maxH) dstH = maxH;
        // Keep even dimensions for clean encoder behavior.
        dstW = (dstW & ~(size_t)1);
        dstH = (dstH & ~(size_t)1);
        if (dstW < 8) dstW = 8;
        if (dstH < 8) dstH = 8;

        size_t needed = dstW * dstH * 3;
        if (needed > _frameBufCap) {
            uint8_t *newBuf = (uint8_t *)realloc(_frameBuf, needed);
            if (!newBuf) {
                [self.lock unlock];
                CVPixelBufferUnlockBaseAddress(imageBuffer, kCVPixelBufferLock_ReadOnly);
                return;
            }
            _frameBuf = newBuf;
            _frameBufCap = needed;
        }

        uint8_t *dst = _frameBuf;
        if (dstW == srcW && dstH == srcH) {
            // Fast 1:1 BGRA -> RGB24 copy (hardware already scaled via SCStreamConfiguration).
            for (size_t y = 0; y < dstH; y++) {
                const uint8_t *srcRow = base + y * bytesPerRow;
                uint8_t *dstRow = dst + (y * dstW) * 3;
                for (size_t x = 0; x < dstW; x++) {
                    const uint8_t *p = srcRow + x * 4;
                    size_t idx = x * 3;
                    dstRow[idx]     = p[2];
                    dstRow[idx + 1] = p[1];
                    dstRow[idx + 2] = p[0];
                }
            }
        } else {
            // Bilinear fit scaling (BGRA -> RGB24).
            double scaleX = (double)srcW / (double)dstW;
            double scaleY = (double)srcH / (double)dstH;
            size_t maxSrcX = srcW - 1;
            size_t maxSrcY = srcH - 1;
            for (size_t dy = 0; dy < dstH; dy++) {
                double fy = ((double)dy + 0.5) * scaleY - 0.5;
                if (fy < 0.0) fy = 0.0;
                size_t sy0 = (size_t)fy;
                if (sy0 > maxSrcY) sy0 = maxSrcY;
                size_t sy1 = (sy0 < maxSrcY) ? (sy0 + 1) : maxSrcY;
                uint32_t wy = (uint32_t)((fy - (double)sy0) * 256.0);
                if (wy > 256) wy = 256;
                uint32_t iwy = 256 - wy;

                const uint8_t *row0 = base + sy0 * bytesPerRow;
                const uint8_t *row1 = base + sy1 * bytesPerRow;
                uint8_t *dstRow = dst + (dy * dstW) * 3;

                for (size_t dx = 0; dx < dstW; dx++) {
                    double fx = ((double)dx + 0.5) * scaleX - 0.5;
                    if (fx < 0.0) fx = 0.0;
                    size_t sx0 = (size_t)fx;
                    if (sx0 > maxSrcX) sx0 = maxSrcX;
                    size_t sx1 = (sx0 < maxSrcX) ? (sx0 + 1) : maxSrcX;
                    uint32_t wx = (uint32_t)((fx - (double)sx0) * 256.0);
                    if (wx > 256) wx = 256;
                    uint32_t iwx = 256 - wx;

                    const uint8_t *p00 = row0 + sx0 * 4;
                    const uint8_t *p01 = row0 + sx1 * 4;
                    const uint8_t *p10 = row1 + sx0 * 4;
                    const uint8_t *p11 = row1 + sx1 * 4;

                    uint32_t w00 = iwx * iwy;
                    uint32_t w01 = wx * iwy;
                    uint32_t w10 = iwx * wy;
                    uint32_t w11 = wx * wy;

                    uint32_t b = (p00[0] * w00 + p01[0] * w01 + p10[0] * w10 + p11[0] * w11) >> 16;
                    uint32_t g = (p00[1] * w00 + p01[1] * w01 + p10[1] * w10 + p11[1] * w11) >> 16;
                    uint32_t r = (p00[2] * w00 + p01[2] * w01 + p10[2] * w10 + p11[2] * w11) >> 16;

                    size_t idx = dx * 3;
                    dstRow[idx]     = (uint8_t)r;
                    dstRow[idx + 1] = (uint8_t)g;
                    dstRow[idx + 2] = (uint8_t)b;
                }
            }
        }

        _frameWidth = (uint16_t)dstW;
        _frameHeight = (uint16_t)dstH;
        _frameSeq += 1;
        [self.lock unlock];
    }

    CVPixelBufferUnlockBaseAddress(imageBuffer, kCVPixelBufferLock_ReadOnly);
}

- (void)handleAudioSampleBuffer:(CMSampleBufferRef)sampleBuffer {
    CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sampleBuffer);
    if (!fmt) return;
    const AudioStreamBasicDescription *asbd = CMAudioFormatDescriptionGetStreamBasicDescription(fmt);
    if (!asbd || asbd->mFormatID != kAudioFormatLinearPCM) return;

    CMItemCount numFrames = CMSampleBufferGetNumSamples(sampleBuffer);
    if (numFrames <= 0) return;

    size_t ablSize = 0;
    OSStatus sizeStatus = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sampleBuffer,
        &ablSize,
        NULL,
        0,
        NULL,
        NULL,
        0,
        NULL
    );
    if (sizeStatus != noErr || ablSize == 0) return;

    AudioBufferList *abl = (AudioBufferList *)malloc(ablSize);
    if (!abl) return;

    CMBlockBufferRef blockBuffer = NULL;
    OSStatus status = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sampleBuffer,
        NULL,
        abl,
        ablSize,
        NULL,
        NULL,
        kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
        &blockBuffer
    );
    if (status != noErr || !blockBuffer) {
        free(abl);
        return;
    }

    BOOL isFloat = (asbd->mFormatFlags & kAudioFormatFlagIsFloat) != 0;
    BOOL isNonInterleaved = (asbd->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
    uint32_t sampleRate = (uint32_t)(asbd->mSampleRate > 0 ? asbd->mSampleRate : 48000.0);

    if (isFloat && asbd->mBitsPerChannel == 32 && abl->mNumberBuffers > 0) {
        [self.lock lock];
        _audioSampleRate = sampleRate;
        if (_audioRing) {
            if (isNonInterleaved) {
                UInt32 numBufs = abl->mNumberBuffers;
                for (CMItemCount i = 0; i < numFrames; i++) {
                    float sum = 0.0f;
                    UInt32 valid = 0;
                    for (UInt32 b = 0; b < numBufs; b++) {
                        AudioBuffer buf = abl->mBuffers[b];
                        if (buf.mData && ((size_t)(i + 1) * sizeof(float) <= buf.mDataByteSize)) {
                            const float *samples = (const float *)buf.mData;
                            sum += samples[i];
                            valid += 1;
                        }
                    }
                    float mono = valid > 0 ? (sum / (float)valid) : 0.0f;
                    if (_audioCount == STREUEN_SCREEN_AUDIO_RING_CAP) {
                        _audioReadPos = (_audioReadPos + 1) % STREUEN_SCREEN_AUDIO_RING_CAP;
                        _audioCount -= 1;
                    }
                    _audioRing[_audioWritePos] = mono;
                    _audioWritePos = (_audioWritePos + 1) % STREUEN_SCREEN_AUDIO_RING_CAP;
                    _audioCount += 1;
                }
            } else {
                AudioBuffer buf = abl->mBuffers[0];
                UInt32 ch = buf.mNumberChannels > 0 ? buf.mNumberChannels : 1;
                size_t totalFloats = buf.mDataByteSize / sizeof(float);
                size_t framesAvail = totalFloats / ch;
                if (framesAvail > (size_t)numFrames) framesAvail = (size_t)numFrames;
                const float *samples = (const float *)buf.mData;
                if (samples) {
                    for (size_t i = 0; i < framesAvail; i++) {
                        float sum = 0.0f;
                        for (UInt32 c = 0; c < ch; c++) {
                            sum += samples[i * ch + c];
                        }
                        float mono = sum / (float)ch;
                        if (_audioCount == STREUEN_SCREEN_AUDIO_RING_CAP) {
                            _audioReadPos = (_audioReadPos + 1) % STREUEN_SCREEN_AUDIO_RING_CAP;
                            _audioCount -= 1;
                        }
                        _audioRing[_audioWritePos] = mono;
                        _audioWritePos = (_audioWritePos + 1) % STREUEN_SCREEN_AUDIO_RING_CAP;
                        _audioCount += 1;
                    }
                }
            }
        }
        [self.lock unlock];
    }

    CFRelease(blockBuffer);
    free(abl);
}

@end

typedef struct StreuenScreenSession {
    void *stream_cf;    // retained SCStream
    void *delegate_cf;  // retained StreuenScreenDelegate
    void *video_q_cf;   // retained dispatch_queue_t
    void *audio_q_cf;   // retained dispatch_queue_t
    char label[256];
} StreuenScreenSession;

// target_kind: 0 = Display (target_id = CGDirectDisplayID), 1 = Application (target_id = pid)
StreuenScreenSession *streuen_macos_screen_start(
    int32_t target_kind,
    uint64_t target_id,
    uint16_t max_width,
    uint16_t max_height,
    uint8_t fps,
    int32_t share_audio,
    char *err_buf,
    size_t err_buf_len
) {
    @autoreleasepool {
        if (err_buf && err_buf_len > 0) err_buf[0] = '\0';

        if (!CGPreflightScreenCaptureAccess()) {
            CGRequestScreenCaptureAccess();
            if (err_buf && err_buf_len > 0) {
                snprintf(
                    err_buf,
                    err_buf_len,
                    "Screen Recording permission required — enable Streuen in System Settings -> Privacy & Security -> Screen & System Audio Recording"
                );
            }
            return NULL;
        }

        if (@available(macOS 12.3, *)) {
            NSError *error = nil;
            SCShareableContent *content = streuen_fetch_shareable_content(&error);
            if (!content) {
                if (err_buf && err_buf_len > 0) {
                    const char *msg = error ? [[error localizedDescription] UTF8String] : "unable to query shareable content";
                    snprintf(err_buf, err_buf_len, "%s", msg ? msg : "unable to query shareable content");
                }
                return NULL;
            }

            SCContentFilter *filter = nil;
            SCDisplay *captureDisplay = nil;
            NSString *resolvedLabel = @"Screen";
            double srcW = 1280.0;
            double srcH = 720.0;
            BOOL wantAudio = NO;

            if (target_kind == 0) {
                // Whole monitor capture (never captures app audio).
                for (SCDisplay *d in content.displays) {
                    if ((uint64_t)d.displayID == target_id) {
                        captureDisplay = d;
                        break;
                    }
                }
                if (!captureDisplay && content.displays.count > 0) {
                    captureDisplay = content.displays.firstObject;
                }
                if (!captureDisplay) {
                    if (err_buf && err_buf_len > 0) {
                        snprintf(err_buf, err_buf_len, "selected monitor not found");
                    }
                    return NULL;
                }
                filter = [[SCContentFilter alloc] initWithDisplay:captureDisplay excludingWindows:@[]];
                srcW = (double)captureDisplay.width;
                srcH = (double)captureDisplay.height;
                resolvedLabel = [NSString stringWithFormat:@"Display %u", (unsigned int)captureDisplay.displayID];
            } else {
                // Single application capture (optionally with isolated per-app audio).
                pid_t wantedPid = (pid_t)target_id;
                SCRunningApplication *chosenApp = nil;
                SCWindow *appMainWindow = nil;
                for (SCWindow *w in content.windows) {
                    if (w.owningApplication && w.owningApplication.processID == wantedPid) {
                        chosenApp = w.owningApplication;
                        if (w.windowLayer == 0 && w.frame.size.width >= 40.0 && w.frame.size.height >= 40.0) {
                            appMainWindow = w;
                            break;
                        }
                    }
                }
                if (!chosenApp) {
                    for (SCRunningApplication *a in content.applications) {
                        if (a.processID == wantedPid) {
                            chosenApp = a;
                            break;
                        }
                    }
                }
                if (!chosenApp) {
                    if (err_buf && err_buf_len > 0) {
                        snprintf(err_buf, err_buf_len, "selected application is no longer running");
                    }
                    return NULL;
                }

                // Pick the display containing the app's primary window, falling back to main display.
                if (appMainWindow) {
                    CGRect winRect = appMainWindow.frame;
                    CGPoint center = CGPointMake(CGRectGetMidX(winRect), CGRectGetMidY(winRect));
                    for (SCDisplay *d in content.displays) {
                        if (CGRectContainsPoint(d.frame, center)) {
                            captureDisplay = d;
                            break;
                        }
                    }
                }
                if (!captureDisplay) {
                    CGDirectDisplayID mainId = CGMainDisplayID();
                    for (SCDisplay *d in content.displays) {
                        if (d.displayID == mainId) {
                            captureDisplay = d;
                            break;
                        }
                    }
                }
                if (!captureDisplay && content.displays.count > 0) {
                    captureDisplay = content.displays.firstObject;
                }
                if (!captureDisplay) {
                    if (err_buf && err_buf_len > 0) {
                        snprintf(err_buf, err_buf_len, "no display available to capture application");
                    }
                    return NULL;
                }

                filter = [[SCContentFilter alloc] initWithDisplay:captureDisplay
                                            includingApplications:@[chosenApp]
                                                 exceptingWindows:@[]];
                srcW = (double)captureDisplay.width;
                srcH = (double)captureDisplay.height;
                resolvedLabel = chosenApp.applicationName ?: @"Application";
                if (share_audio != 0) {
                    if (@available(macOS 13.0, *)) {
                        wantAudio = YES;
                    }
                }
            }

            SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
            uint16_t mw = max_width >= 160 ? max_width : 1280;
            uint16_t mh = max_height >= 120 ? max_height : 720;
            double scale = 1.0;
            if (srcW > (double)mw || srcH > (double)mh) {
                double sx = (double)mw / srcW;
                double sy = (double)mh / srcH;
                scale = sx < sy ? sx : sy;
            }
            size_t cfgW = (size_t)(srcW * scale + 0.5) & ~(size_t)1;
            size_t cfgH = (size_t)(srcH * scale + 0.5) & ~(size_t)1;
            if (cfgW < 16) cfgW = 16;
            if (cfgH < 16) cfgH = 16;

            cfg.width = cfgW;
            cfg.height = cfgH;
            cfg.scalesToFit = YES;
            cfg.pixelFormat = kCVPixelFormatType_32BGRA;
            cfg.showsCursor = YES;
            cfg.queueDepth = 3;
            uint8_t clampedFps = fps < 2 ? 2 : (fps > 30 ? 30 : fps);
            cfg.minimumFrameInterval = CMTimeMake(1, clampedFps);

            if (@available(macOS 13.0, *)) {
                cfg.capturesAudio = wantAudio;
                if (wantAudio) {
                    cfg.excludesCurrentProcessAudio = YES;
                    cfg.sampleRate = 48000;
                    cfg.channelCount = 2;
                }
            }

            StreuenScreenDelegate *delegate = [[StreuenScreenDelegate alloc] initWithMaxWidth:mw maxHeight:mh];
            SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:delegate];
            dispatch_queue_t videoQueue = dispatch_queue_create("com.streuen.screen.video", DISPATCH_QUEUE_SERIAL);
            dispatch_queue_t audioQueue = NULL;

            NSError *addErr = nil;
            if (![stream addStreamOutput:delegate type:SCStreamOutputTypeScreen sampleHandlerQueue:videoQueue error:&addErr]) {
                if (err_buf && err_buf_len > 0) {
                    const char *msg = addErr ? [[addErr localizedDescription] UTF8String] : "failed to attach screen output";
                    snprintf(err_buf, err_buf_len, "%s", msg ? msg : "failed to attach screen output");
                }
                return NULL;
            }

            if (wantAudio) {
                if (@available(macOS 13.0, *)) {
                    audioQueue = dispatch_queue_create("com.streuen.screen.audio", DISPATCH_QUEUE_SERIAL);
                    NSError *audErr = nil;
                    if (![stream addStreamOutput:delegate type:SCStreamOutputTypeAudio sampleHandlerQueue:audioQueue error:&audErr]) {
                        // Video can continue even if audio output failed to attach; log via err_buf only on fatal error.
                        (void)audErr;
                    }
                }
            }

            __block NSError *startErr = nil;
            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            [stream startCaptureWithCompletionHandler:^(NSError *err) {
                startErr = err;
                dispatch_semaphore_signal(sem);
            }];
            dispatch_time_t timeout = dispatch_time(DISPATCH_TIME_NOW, (int64_t)4000 * NSEC_PER_MSEC);
            if (dispatch_semaphore_wait(sem, timeout) != 0) {
                if (err_buf && err_buf_len > 0) {
                    snprintf(err_buf, err_buf_len, "timed out starting ScreenCaptureKit stream");
                }
                return NULL;
            }
            if (startErr) {
                if (err_buf && err_buf_len > 0) {
                    const char *msg = [[startErr localizedDescription] UTF8String];
                    snprintf(err_buf, err_buf_len, "%s", msg ? msg : "failed to start screen capture");
                }
                return NULL;
            }

            StreuenScreenSession *handle = (StreuenScreenSession *)calloc(1, sizeof(StreuenScreenSession));
            if (!handle) {
                [stream stopCaptureWithCompletionHandler:^(NSError *e) { (void)e; }];
                return NULL;
            }
            handle->stream_cf = (void *)CFBridgingRetain(stream);
            handle->delegate_cf = (void *)CFBridgingRetain(delegate);
            handle->video_q_cf = (void *)CFBridgingRetain(videoQueue);
            if (audioQueue) {
                handle->audio_q_cf = (void *)CFBridgingRetain(audioQueue);
            }
            const char *lbl = [resolvedLabel UTF8String];
            snprintf(handle->label, sizeof(handle->label), "%s", lbl ? lbl : "Screen");
            return handle;
        }

        if (err_buf && err_buf_len > 0) {
            snprintf(err_buf, err_buf_len, "ScreenCaptureKit requires macOS 12.3+");
        }
        return NULL;
    }
}

const char *streuen_macos_screen_label(const StreuenScreenSession *handle) {
    if (!handle) return "";
    return handle->label;
}

// Copies the latest RGB24 screen frame into `out_buf` if seq > *last_seq_inout.
// Returns 1 if copied, 0 if no new frame, -1 if `out_buf_len` is too small (writes needed dims).
int32_t streuen_macos_screen_read_frame(
    StreuenScreenSession *handle,
    uint16_t max_width,
    uint16_t max_height,
    uint64_t *last_seq_inout,
    uint16_t *out_width,
    uint16_t *out_height,
    uint8_t *out_buf,
    size_t out_buf_len
) {
    if (!handle || !last_seq_inout || !out_width || !out_height || !out_buf) return 0;
    @autoreleasepool {
        if (@available(macOS 12.3, *)) {
            StreuenScreenDelegate *delegate = (__bridge StreuenScreenDelegate *)handle->delegate_cf;
            if (!delegate) return 0;

            int32_t res = 0;
            [delegate.lock lock];
            if (max_width >= 160 && max_height >= 120) {
                delegate.maxWidth = max_width;
                delegate.maxHeight = max_height;
            }
            if (delegate.frameSeq > *last_seq_inout && delegate.frameBuf && delegate.frameWidth > 0 && delegate.frameHeight > 0) {
                size_t need = (size_t)delegate.frameWidth * (size_t)delegate.frameHeight * 3;
                *out_width = delegate.frameWidth;
                *out_height = delegate.frameHeight;
                if (out_buf_len >= need) {
                    memcpy(out_buf, delegate.frameBuf, need);
                    *last_seq_inout = delegate.frameSeq;
                    res = 1;
                } else {
                    res = -1;
                }
            }
            [delegate.lock unlock];
            return res;
        }
        return 0;
    }
}

// Drains up to `max_samples` mono float32 audio samples into `out_samples`.
// Returns number of samples drained and writes the captured sample rate to `*out_sample_rate`.
size_t streuen_macos_screen_read_audio(
    StreuenScreenSession *handle,
    float *out_samples,
    size_t max_samples,
    uint32_t *out_sample_rate
) {
    if (!handle || !out_samples || max_samples == 0) return 0;
    @autoreleasepool {
        if (@available(macOS 12.3, *)) {
            StreuenScreenDelegate *delegate = (__bridge StreuenScreenDelegate *)handle->delegate_cf;
            if (!delegate) return 0;

            size_t drained = 0;
            [delegate.lock lock];
            if (out_sample_rate) {
                *out_sample_rate = delegate.audioSampleRate > 0 ? delegate.audioSampleRate : 48000;
            }
            size_t avail = delegate.audioCount;
            size_t toTake = avail < max_samples ? avail : max_samples;
            for (size_t i = 0; i < toTake; i++) {
                out_samples[i] = delegate.audioRing[delegate.audioReadPos];
                delegate.audioReadPos = (delegate.audioReadPos + 1) % STREUEN_SCREEN_AUDIO_RING_CAP;
            }
            delegate.audioCount -= toTake;
            drained = toTake;
            [delegate.lock unlock];
            return drained;
        }
        return 0;
    }
}

// Returns 1 if the SCStream stopped unexpectedly (e.g., shared app exited), copying reason into `reason_buf`.
int32_t streuen_macos_screen_check_ended(
    StreuenScreenSession *handle,
    char *reason_buf,
    size_t reason_buf_len
) {
    if (!handle) return 1;
    @autoreleasepool {
        if (@available(macOS 12.3, *)) {
            StreuenScreenDelegate *delegate = (__bridge StreuenScreenDelegate *)handle->delegate_cf;
            if (!delegate) return 1;
            int32_t ended = 0;
            [delegate.lock lock];
            if (delegate.streamEnded) {
                ended = 1;
                if (reason_buf && reason_buf_len > 0) {
                    const char *msg = delegate.endedReason ? [delegate.endedReason UTF8String] : "Screen share ended";
                    snprintf(reason_buf, reason_buf_len, "%s", msg ? msg : "Screen share ended");
                }
            }
            [delegate.lock unlock];
            return ended;
        }
        return 0;
    }
}

void streuen_macos_screen_stop(StreuenScreenSession *handle) {
    if (!handle) return;
    @autoreleasepool {
        if (@available(macOS 12.3, *)) {
            if (handle->stream_cf) {
                SCStream *stream = (__bridge_transfer SCStream *)handle->stream_cf;
                dispatch_semaphore_t sem = dispatch_semaphore_create(0);
                [stream stopCaptureWithCompletionHandler:^(NSError *err) {
                    (void)err;
                    dispatch_semaphore_signal(sem);
                }];
                dispatch_time_t timeout = dispatch_time(DISPATCH_TIME_NOW, (int64_t)1500 * NSEC_PER_MSEC);
                dispatch_semaphore_wait(sem, timeout);
                handle->stream_cf = NULL;
            }
            if (handle->delegate_cf) {
                (void)(__bridge_transfer StreuenScreenDelegate *)handle->delegate_cf;
                handle->delegate_cf = NULL;
            }
            if (handle->video_q_cf) {
                (void)(__bridge_transfer id)handle->video_q_cf;
                handle->video_q_cf = NULL;
            }
            if (handle->audio_q_cf) {
                (void)(__bridge_transfer id)handle->audio_q_cf;
                handle->audio_q_cf = NULL;
            }
        }
        free(handle);
    }
}
