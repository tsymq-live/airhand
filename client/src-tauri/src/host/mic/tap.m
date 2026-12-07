#import <AVFAudio/AVFAudio.h>
#import <CoreAudio/AudioHardwareTapping.h>
#import <CoreAudio/CATapDescription.h>
#import <Foundation/Foundation.h>
#include <unistd.h>
#include "pcm.h"

@interface AHMicSamples : NSObject { @public AHPCM pcm; }
@end
@implementation AHMicSamples
@end

@interface AHMicOutput : NSObject {
@public
    AHMicSamples *samples;
    AVAudioEngine *engine;
    AudioObjectID tap, device;
}
@end
@implementation AHMicOutput
@end

static OSStatus translate(AudioObjectPropertySelector selector, UInt32 size, const void *key,
                          AudioObjectID *object) {
    AudioObjectPropertyAddress prop = {selector, kAudioObjectPropertyScopeGlobal,
                                       kAudioObjectPropertyElementMain};
    UInt32 bytes = sizeof(*object);
    *object = kAudioObjectUnknown;
    return AudioObjectGetPropertyData(kAudioObjectSystemObject, &prop, size, key, &bytes, object);
}

static int failure(char *error, size_t size, const char *operation, OSStatus status) {
    if (error && size > 0) snprintf(error, size, "%s (Core Audio %d)", operation, (int)status);
    return -1;
}

static int cleanup(const char *uid, const char *uuid, char *error, size_t size) API_AVAILABLE(macos(14.2)) {
    if (!uid || !uuid) {
        if (error && size > 0) snprintf(error, size, "missing microphone identifiers");
        return -1;
    }
    NSString *keys[] = {@(uid), @(uuid)};
    AudioObjectPropertySelector selectors[] = {kAudioHardwarePropertyTranslateUIDToDevice,
                                                kAudioHardwarePropertyTranslateUIDToTap};
    int result = 0;
    for (int i = 0; i < 2; ++i) {
        CFStringRef key = (__bridge CFStringRef)keys[i];
        AudioObjectID id;
        OSStatus status = translate(selectors[i], sizeof(key), &key, &id);
        if (status == kAudioHardwareBadObjectError || status == kAudioHardwareUnknownPropertyError) {
            status = noErr;
        } else if (!status && id != kAudioObjectUnknown) {
            status = i == 0 ? AudioHardwareDestroyAggregateDevice(id) : AudioHardwareDestroyProcessTap(id);
            if (status == kAudioHardwareBadObjectError || status == kAudioHardwareUnknownPropertyError) {
                status = noErr;
            }
        }
        if (status) result = failure(error, size, i == 0 ? "remove Airhand Plus Microphone" : "remove Airhand Plus audio tap", status);
    }
    return result;
}

int ah_mic_cleanup(const char *uid, const char *uuid, char *error, size_t size) API_AVAILABLE(macos(14.2)) {
    @autoreleasepool { return cleanup(uid, uuid, error, size); }
}

static OSStatus closeOutput(AHMicOutput *output) API_AVAILABLE(macos(14.2)) {
    if (!output) return noErr;
    [output->engine stop];
    OSStatus deviceStatus = output->device != kAudioObjectUnknown
        ? AudioHardwareDestroyAggregateDevice(output->device)
        : noErr;
    OSStatus tapStatus = output->tap != kAudioObjectUnknown
        ? AudioHardwareDestroyProcessTap(output->tap)
        : noErr;
    output->device = kAudioObjectUnknown;
    output->tap = kAudioObjectUnknown;
    return deviceStatus ? deviceStatus : tapStatus;
}

static bool startEngine(AHMicOutput *output, char *error, size_t size) {
    AHMicSamples *samples = [AHMicSamples new];
    output->samples = samples;
    AVAudioFormat *format = [[AVAudioFormat alloc] initStandardFormatWithSampleRate:AH_PCM_RATE channels:1];
    AVAudioSourceNode *source = [[AVAudioSourceNode alloc] initWithFormat:format renderBlock:
        ^OSStatus(BOOL *silence, const AudioTimeStamp *time, AVAudioFrameCount count, AudioBufferList *buffers) {
            (void)time;
            if (!buffers || buffers->mNumberBuffers == 0) {
                if (silence) *silence = YES;
                return noErr;
            }
            AudioBuffer *buf = &buffers->mBuffers[0];
            UInt32 maxFrames = buf->mDataByteSize / (UInt32)sizeof(float);
            UInt32 toRead = count < maxFrames ? count : maxFrames;
            if (buf->mData && toRead > 0) {
                ah_read(&samples->pcm, buf->mData, toRead);
            }
            for (UInt32 i = 1; i < buffers->mNumberBuffers; ++i) {
                if (buffers->mBuffers[i].mData && buffers->mBuffers[i].mDataByteSize > 0) {
                    memset(buffers->mBuffers[i].mData, 0, buffers->mBuffers[i].mDataByteSize);
                }
            }
            if (silence) *silence = (toRead == 0);
            return noErr;
        }];
    output->engine = [AVAudioEngine new];
    [output->engine attachNode:source];
    [output->engine connect:source to:output->engine.mainMixerNode format:format];
    NSError *cause = nil;
    if (![output->engine startAndReturnError:&cause]) {
        if (error && size > 0) {
            snprintf(error, size, "start microphone audio engine (%s %ld)",
                     cause.domain.UTF8String ?: "unknown", (long)cause.code);
        }
        return false;
    }
    return true;
}

static void *openOutput(const char *uid, const char *uuid, const char *name, char *error, size_t size) API_AVAILABLE(macos(14.2)) {
    if (!uid || !uuid || !name) {
        if (error && size > 0) snprintf(error, size, "invalid microphone parameters");
        return NULL;
    }
    if (cleanup(uid, uuid, error, size) < 0) return NULL;
    AHMicOutput *output = [AHMicOutput new];
    output->tap = kAudioObjectUnknown;
    output->device = kAudioObjectUnknown;
    @try {
        if (startEngine(output, error, size)) {
            pid_t pid = getpid();
            AudioObjectID process;
            OSStatus status = translate(kAudioHardwarePropertyTranslatePIDToProcessObject, sizeof(pid), &pid, &process);
            if (status || !process) {
                failure(error, size, "find the microphone playout process", status);
            } else {
                CATapDescription *desc = [[CATapDescription alloc] initMonoMixdownOfProcesses:@[@(process)]];
                NSUUID *nsUuid = [[NSUUID alloc] initWithUUIDString:@(uuid)];
                if (!desc || !nsUuid) {
                    if (error && size > 0) snprintf(error, size, "create microphone tap description");
                } else {
                    desc.name = @(name);
                    desc.UUID = nsUuid;
                    desc.privateTap = NO;
                    desc.muteBehavior = CATapMuted;
                    status = AudioHardwareCreateProcessTap(desc, &output->tap);
                    if (status) {
                        failure(error, size, "create microphone tap", status);
                    } else {
                        NSDictionary *settings = @{
                            @kAudioAggregateDeviceUIDKey: @(uid), @kAudioAggregateDeviceNameKey: @(name),
                            @kAudioAggregateDeviceIsPrivateKey: @0,
                            @kAudioAggregateDeviceTapListKey: @[@{@kAudioSubTapUIDKey: desc.UUID.UUIDString,
                                                                  @kAudioSubTapDriftCompensationKey: @YES}]
                        };
                        status = AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)settings, &output->device);
                        if (!status) return (__bridge_retained void *)output;
                        failure(error, size, "publish Airhand Plus Microphone", status);
                    }
                }
            }
        }
    } @catch (NSException *exception) {
        if (error && size > 0) {
            snprintf(error, size, "configure microphone audio engine (%s)", exception.name.UTF8String ?: "unknown");
        }
    }
    closeOutput(output);
    return NULL;
}

void *ah_mic_open(const char *uid, const char *uuid, const char *name, char *error, size_t size) API_AVAILABLE(macos(14.2)) {
    @autoreleasepool { return openOutput(uid, uuid, name, error, size); }
}

int ah_mic_queued(void *handle, char *error, size_t size) {
    if (!handle) {
        if (error && size > 0) snprintf(error, size, "invalid microphone handle");
        return -1;
    }
    AHMicOutput *output = (__bridge AHMicOutput *)handle;
    if (!output->engine.running || !output->samples) {
        if (error && size > 0) snprintf(error, size, "microphone audio engine stopped");
        return -1;
    }
    return (int)ah_queued(&output->samples->pcm);
}

void ah_mic_write(void *handle, const uint8_t *bytes, uint32_t frames) {
    if (!handle || !bytes || frames == 0) return;
    AHMicOutput *output = (__bridge AHMicOutput *)handle;
    if (!output->samples) return;
    ah_write(&output->samples->pcm, bytes, frames);
}

int ah_mic_close(void *handle, char *error, size_t size) API_AVAILABLE(macos(14.2)) {
    if (!handle) return 0;
    @autoreleasepool {
        AHMicOutput *output = (__bridge_transfer AHMicOutput *)handle;
        OSStatus status = closeOutput(output);
        return status ? failure(error, size, "close Airhand Plus Microphone", status) : 0;
    }
}
