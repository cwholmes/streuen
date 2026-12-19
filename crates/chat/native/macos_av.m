// Native macOS AVFoundation camera discovery, live RGB24 capture, and microphone/camera
// privacy permission helpers for Streuen.
//
// Compiled only on macOS native targets via `crates/chat/build.rs`.

#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// Permission status codes returned to Rust:
//   0 = NotDetermined / Unknown
//   1 = Authorized
//   2 = Denied
//   3 = Restricted
static int32_t streuen_request_media_access(AVMediaType mediaType, int32_t timeoutMs) {
    AVAuthorizationStatus status = [AVCaptureDevice authorizationStatusForMediaType:mediaType];
    if (status == AVAuthorizationStatusAuthorized) {
        return 1;
    }
    if (status == AVAuthorizationStatusDenied) {
        return 2;
    }
    if (status == AVAuthorizationStatusRestricted) {
        return 3;
    }

    // Request permission and wait briefly (bounded so headless tests never hang).
    __block BOOL granted = NO;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [AVCaptureDevice requestAccessForMediaType:mediaType completionHandler:^(BOOL ok) {
        granted = ok;
        dispatch_semaphore_signal(sem);
    }];

    if (timeoutMs > 0) {
        dispatch_time_t waitTime =
            dispatch_time(DISPATCH_TIME_NOW, (int64_t)timeoutMs * NSEC_PER_MSEC);
        long res = dispatch_semaphore_wait(sem, waitTime);
        if (res != 0) {
            // Still awaiting user prompt response.
            return 0;
        }
    }
    return granted ? 1 : 2;
}

int32_t streuen_macos_request_audio_permission(int32_t timeout_ms) {
    @autoreleasepool {
        return streuen_request_media_access(AVMediaTypeAudio, timeout_ms);
    }
}

int32_t streuen_macos_request_video_permission(int32_t timeout_ms) {
    @autoreleasepool {
        return streuen_request_media_access(AVMediaTypeVideo, timeout_ms);
    }
}

int32_t streuen_macos_audio_permission_status(void) {
    @autoreleasepool {
        AVAuthorizationStatus status =
            [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
        if (status == AVAuthorizationStatusAuthorized) return 1;
        if (status == AVAuthorizationStatusDenied) return 2;
        if (status == AVAuthorizationStatusRestricted) return 3;
        return 0;
    }
}

int32_t streuen_macos_video_permission_status(void) {
    @autoreleasepool {
        AVAuthorizationStatus status =
            [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
        if (status == AVAuthorizationStatusAuthorized) return 1;
        if (status == AVAuthorizationStatusDenied) return 2;
        if (status == AVAuthorizationStatusRestricted) return 3;
        return 0;
    }
}

static NSArray<AVCaptureDevice *> *streuen_discover_video_devices(void) {
    NSMutableArray<AVCaptureDeviceType> *types = [NSMutableArray arrayWithObject:AVCaptureDeviceTypeBuiltInWideAngleCamera];
#if defined(__MAC_14_0)
    if (@available(macOS 14.0, *)) {
        [types addObject:AVCaptureDeviceTypeExternal];
        [types addObject:AVCaptureDeviceTypeContinuityCamera];
    } else
#endif
    {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [types addObject:AVCaptureDeviceTypeExternalUnknown];
#pragma clang diagnostic pop
    }

    AVCaptureDeviceDiscoverySession *session =
        [AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:types
                                                               mediaType:AVMediaTypeVideo
                                                                position:AVCaptureDevicePositionUnspecified];
    return session.devices ?: @[];
}

// Returns a newly allocated UTF-8 string with one camera per line: "<uniqueID>\t<localizedName>\n".
// Caller must free with `streuen_macos_free_string`.
char *streuen_macos_list_cameras(void) {
    @autoreleasepool {
        NSArray<AVCaptureDevice *> *devices = streuen_discover_video_devices();
        NSMutableString *out = [NSMutableString string];
        for (AVCaptureDevice *dev in devices) {
            NSString *uid = [dev.uniqueID stringByReplacingOccurrencesOfString:@"\t" withString:@" "];
            NSString *name = [dev.localizedName stringByReplacingOccurrencesOfString:@"\t" withString:@" "];
            uid = [uid stringByReplacingOccurrencesOfString:@"\n" withString:@" "];
            name = [name stringByReplacingOccurrencesOfString:@"\n" withString:@" "];
            [out appendFormat:@"%@\t%@\n", uid, name];
        }
        const char *utf8 = [out UTF8String];
        if (!utf8) return NULL;
        return strdup(utf8);
    }
}

void streuen_macos_free_string(char *ptr) {
    if (ptr) {
        free(ptr);
    }
}

// ============================================================================
// Live AVCaptureSession Camera Capture Handle
// ============================================================================

@interface StreuenCameraDelegate : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate>
@property (nonatomic, assign) uint16_t targetWidth;
@property (nonatomic, assign) uint16_t targetHeight;
@property (nonatomic, assign) uint8_t *frameBuf;
@property (nonatomic, assign) size_t frameBufLen;
@property (nonatomic, assign) uint64_t frameSeq;
@property (nonatomic, strong) NSLock *lock;
@end

@implementation StreuenCameraDelegate

- (instancetype)initWithWidth:(uint16_t)w height:(uint16_t)h {
    self = [super init];
    if (self) {
        _targetWidth = w;
        _targetHeight = h;
        _frameBufLen = (size_t)w * (size_t)h * 3;
        _frameBuf = (uint8_t *)calloc(1, _frameBufLen);
        _frameSeq = 0;
        _lock = [[NSLock alloc] init];
    }
    return self;
}

- (void)dealloc {
    if (_frameBuf) {
        free(_frameBuf);
        _frameBuf = NULL;
    }
}

- (void)updateTargetWidth:(uint16_t)w height:(uint16_t)h {
    [self.lock lock];
    if (w > 0 && h > 0 && (w != _targetWidth || h != _targetHeight)) {
        size_t newLen = (size_t)w * (size_t)h * 3;
        uint8_t *newBuf = (uint8_t *)calloc(1, newLen);
        if (newBuf) {
            free(_frameBuf);
            _frameBuf = newBuf;
            _frameBufLen = newLen;
            _targetWidth = w;
            _targetHeight = h;
        }
    }
    [self.lock unlock];
}

- (void)captureOutput:(AVCaptureOutput *)output
didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
       fromConnection:(AVCaptureConnection *)connection {
    (void)output;
    (void)connection;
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
        uint16_t dstW = _targetWidth;
        uint16_t dstH = _targetHeight;
        uint8_t *dst = _frameBuf;
        if (dst && dstW > 0 && dstH > 0) {
            // Simple 2x2 area-sampled BGRA -> RGB24 downscale for crisp terminal & canvas video.
            for (size_t dy = 0; dy < dstH; dy++) {
                size_t sy0 = (dy * srcH) / dstH;
                size_t sy1 = ((dy * srcH) + (srcH / 2)) / dstH;
                if (sy1 >= srcH) sy1 = srcH - 1;
                const uint8_t *row0 = base + sy0 * bytesPerRow;
                const uint8_t *row1 = base + sy1 * bytesPerRow;

                for (size_t dx = 0; dx < dstW; dx++) {
                    size_t sx0 = (dx * srcW) / dstW;
                    size_t sx1 = ((dx * srcW) + (srcW / 2)) / dstW;
                    if (sx1 >= srcW) sx1 = srcW - 1;

                    const uint8_t *p00 = row0 + sx0 * 4;
                    const uint8_t *p01 = row0 + sx1 * 4;
                    const uint8_t *p10 = row1 + sx0 * 4;
                    const uint8_t *p11 = row1 + sx1 * 4;

                    // BGRA pixel order -> RGB24
                    uint32_t b = p00[0] + p01[0] + p10[0] + p11[0];
                    uint32_t g = p00[1] + p01[1] + p10[1] + p11[1];
                    uint32_t r = p00[2] + p01[2] + p10[2] + p11[2];

                    size_t idx = (dy * dstW + dx) * 3;
                    dst[idx]     = (uint8_t)(r >> 2);
                    dst[idx + 1] = (uint8_t)(g >> 2);
                    dst[idx + 2] = (uint8_t)(b >> 2);
                }
            }
            _frameSeq += 1;
        }
        [self.lock unlock];
    }

    CVPixelBufferUnlockBaseAddress(imageBuffer, kCVPixelBufferLock_ReadOnly);
}

@end

typedef struct StreuenCameraSession {
    void *session_cf;   // retained AVCaptureSession
    void *delegate_cf;  // retained StreuenCameraDelegate
    void *queue_cf;     // dispatch_queue_t (retained via CFBridgingRetain)
    char device_name[256];
} StreuenCameraSession;

StreuenCameraSession *streuen_macos_camera_start(
    const char *desired_name_or_id,
    uint16_t width,
    uint16_t height,
    char *err_buf,
    size_t err_buf_len
) {
    @autoreleasepool {
        if (err_buf && err_buf_len > 0) err_buf[0] = '\0';

        int32_t perm = streuen_request_media_access(AVMediaTypeVideo, 1500);
        if (perm == 2 || perm == 3) {
            if (err_buf && err_buf_len > 0) {
                snprintf(err_buf, err_buf_len, "camera permission denied");
            }
            return NULL;
        }

        NSArray<AVCaptureDevice *> *devices = streuen_discover_video_devices();
        AVCaptureDevice *chosen = nil;
        if (desired_name_or_id && desired_name_or_id[0] != '\0') {
            NSString *wanted = [NSString stringWithUTF8String:desired_name_or_id];
            for (AVCaptureDevice *dev in devices) {
                if ([dev.localizedName isEqualToString:wanted] || [dev.uniqueID isEqualToString:wanted]) {
                    chosen = dev;
                    break;
                }
            }
        }
        if (!chosen) {
            chosen = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
        }
        if (!chosen && devices.count > 0) {
            chosen = devices.firstObject;
        }
        if (!chosen) {
            if (err_buf && err_buf_len > 0) {
                snprintf(err_buf, err_buf_len, "no camera device found");
            }
            return NULL;
        }

        NSError *error = nil;
        AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:chosen error:&error];
        if (!input || error) {
            if (err_buf && err_buf_len > 0) {
                const char *msg = error ? [[error localizedDescription] UTF8String] : "camera input open failed";
                snprintf(err_buf, err_buf_len, "%s", msg ? msg : "camera input open failed");
            }
            return NULL;
        }

        AVCaptureSession *session = [[AVCaptureSession alloc] init];
        if ([session canSetSessionPreset:AVCaptureSessionPreset352x288]) {
            session.sessionPreset = AVCaptureSessionPreset352x288;
        } else if ([session canSetSessionPreset:AVCaptureSessionPreset640x480]) {
            session.sessionPreset = AVCaptureSessionPreset640x480;
        }

        if (![session canAddInput:input]) {
            if (err_buf && err_buf_len > 0) {
                snprintf(err_buf, err_buf_len, "unable to attach camera input");
            }
            return NULL;
        }
        [session addInput:input];

        AVCaptureVideoDataOutput *output = [[AVCaptureVideoDataOutput alloc] init];
        output.alwaysDiscardsLateVideoFrames = YES;
        output.videoSettings = @{
            (NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)
        };

        StreuenCameraDelegate *delegate = [[StreuenCameraDelegate alloc] initWithWidth:width height:height];
        dispatch_queue_t queue = dispatch_queue_create("com.streuen.camera.capture", DISPATCH_QUEUE_SERIAL);
        [output setSampleBufferDelegate:delegate queue:queue];

        if (![session canAddOutput:output]) {
            if (err_buf && err_buf_len > 0) {
                snprintf(err_buf, err_buf_len, "unable to attach camera output");
            }
            return NULL;
        }
        [session addOutput:output];
        [session startRunning];

        StreuenCameraSession *handle = (StreuenCameraSession *)calloc(1, sizeof(StreuenCameraSession));
        if (!handle) {
            [session stopRunning];
            return NULL;
        }
        handle->session_cf = (void *)CFBridgingRetain(session);
        handle->delegate_cf = (void *)CFBridgingRetain(delegate);
        handle->queue_cf = (void *)CFBridgingRetain(queue);
        const char *devName = [chosen.localizedName UTF8String];
        snprintf(handle->device_name, sizeof(handle->device_name), "%s", devName ? devName : "Camera");
        return handle;
    }
}

const char *streuen_macos_camera_device_name(const StreuenCameraSession *handle) {
    if (!handle) return "";
    return handle->device_name;
}

// Copies the latest captured RGB24 frame into `out_buf` (must be at least `width * height * 3` bytes).
// Updates target resolution if changed. Returns `1` if a new frame (seq > last_seq) was copied, `0` otherwise.
int32_t streuen_macos_camera_read_frame(
    StreuenCameraSession *handle,
    uint16_t width,
    uint16_t height,
    uint64_t *last_seq_inout,
    uint8_t *out_buf,
    size_t out_buf_len
) {
    if (!handle || !out_buf || !last_seq_inout) return 0;
    @autoreleasepool {
        StreuenCameraDelegate *delegate = (__bridge StreuenCameraDelegate *)handle->delegate_cf;
        if (!delegate) return 0;

        [delegate updateTargetWidth:width height:height];

        int32_t copied = 0;
        [delegate.lock lock];
        size_t need = (size_t)delegate.targetWidth * (size_t)delegate.targetHeight * 3;
        if (delegate.frameSeq > *last_seq_inout && delegate.frameBuf && delegate.frameBufLen == need && out_buf_len >= need) {
            memcpy(out_buf, delegate.frameBuf, need);
            *last_seq_inout = delegate.frameSeq;
            copied = 1;
        }
        [delegate.lock unlock];
        return copied;
    }
}

void streuen_macos_camera_stop(StreuenCameraSession *handle) {
    if (!handle) return;
    @autoreleasepool {
        if (handle->session_cf) {
            AVCaptureSession *session = (__bridge_transfer AVCaptureSession *)handle->session_cf;
            [session stopRunning];
            handle->session_cf = NULL;
        }
        if (handle->delegate_cf) {
            (void)(__bridge_transfer StreuenCameraDelegate *)handle->delegate_cf;
            handle->delegate_cf = NULL;
        }
        if (handle->queue_cf) {
            (void)(__bridge_transfer id)handle->queue_cf;
            handle->queue_cf = NULL;
        }
        free(handle);
    }
}
