package com.limelight.binding.audio;

import android.media.AudioTrack;
import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class AndroidAudioRendererRecoveryTest {
    @Test
    public void classifiesDeadObjectAndInvalidOperationAsRecoverable() {
        assertTrue(AndroidAudioRenderer.isRecoverableWriteError(AudioTrack.ERROR_DEAD_OBJECT));
        assertTrue(AndroidAudioRenderer.isRecoverableWriteError(AudioTrack.ERROR_INVALID_OPERATION));
        assertFalse(AndroidAudioRenderer.isRecoverableWriteError(0));
        assertFalse(AndroidAudioRenderer.isRecoverableWriteError(240));
        assertFalse(AndroidAudioRenderer.isRecoverableWriteError(AudioTrack.ERROR_BAD_VALUE));
    }

    @Test
    public void recoveryBackoffIsBounded() {
        assertEquals(500L, AndroidAudioRenderer.nextBackoffMs(250L));
        assertEquals(1000L, AndroidAudioRenderer.nextBackoffMs(500L));
        assertEquals(2000L, AndroidAudioRenderer.nextBackoffMs(1000L));
        assertEquals(2000L, AndroidAudioRenderer.nextBackoffMs(2000L));
    }
}
