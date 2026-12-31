# Retain debug attributes required for Play Console mapping deobfuscation,
# generic signatures, inner classes, and WebView @JavascriptInterface discovery.
-keepattributes SourceFile,LineNumberTable,Signature,InnerClasses,EnclosingMethod,JavascriptInterface

# Honor @Keep annotations if present in app or AndroidX dependencies.
-keep @androidx.annotation.Keep class * { *; }
-keepclassmembers class * {
    @androidx.annotation.Keep *;
}

# Root flavor reflective evdev capture provider (Class.forName in EvdevCaptureProviderShim).
-keep class com.limelight.binding.input.evdev.EvdevCaptureProvider { *; }
-keep class com.limelight.binding.input.evdev.* { *; }

# Moonlight / Rust streaming JNI bridge and native-to-Java callbacks.
-keep class com.limelight.nvstream.jni.MoonBridge { *; }
-keep interface com.limelight.nvstream.jni.MoonBridge$CodecBackend {
    int step(int, int);
}
-keepclassmembers class * implements com.limelight.nvstream.jni.MoonBridge$CodecBackend {
    int step(int, int);
}
-keep class com.limelight.nvstream.jni.MoonBridge$AudioConfiguration { *; }
-keep class com.limelight.nvstream.jni.AndroidSessionDisplayPolicy {
    public static native int[] resolutions(...);
}

# Keep all native method declarations and their descriptor classes.
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}

# Explicit JNI entry points and Rust-to-Java callbacks.
-keepclasseswithmembernames,includedescriptorclasses class com.limelight.binding.crypto.AndroidCryptoProvider { native <methods>; }
-keepclasseswithmembernames,includedescriptorclasses class com.limelight.binding.input.touch.RelativeTouchContext { native <methods>; }
-keepclasseswithmembernames,includedescriptorclasses class com.limelight.nvstream.http.HostXml { native <methods>; }
-keepclasseswithmembernames,includedescriptorclasses class com.limelight.piulink.NativeTunnel { native <methods>; }
-keepclasseswithmembernames,includedescriptorclasses class com.limelight.piulink.PiuLinkRustBridge { native <methods>; }
-keepclassmembers class com.limelight.piulink.PiuLinkRustBridge {
    public static void onNdkFirstFrameRendered();
}

# WebView JavaScript bridges (MatteHomeController, TerminalActivity).
-keepclassmembers class * {
    @android.webkit.JavascriptInterface <methods>;
}

# Parcelable and Serializable safety rules.
-keepclassmembers class * implements android.os.Parcelable {
    public static final ** CREATOR;
}
-keepclassmembers class * implements java.io.Serializable {
    static final long serialVersionUID;
    private static final java.io.ObjectStreamField[] serialPersistentFields;
    private void writeObject(java.io.ObjectOutputStream);
    private void readObject(java.io.ObjectInputStream);
    java.lang.Object writeReplace();
    java.lang.Object readResolve();
}

# Custom Preference subclasses instantiated via XML.
-keep public class com.limelight.preferences.** extends android.preference.Preference {
    public <init>(android.content.Context);
    public <init>(android.content.Context, android.util.AttributeSet);
    public <init>(android.content.Context, android.util.AttributeSet, int);
    public <init>(android.content.Context, android.util.AttributeSet, int, int);
}

# Optional third-party desktop/JVM references not present on Android.
-dontwarn javax.naming.**
-dontwarn org.slf4j.**
-dontwarn com.sun.jna.**
-dontwarn org.apache.logging.log4j.**
-dontwarn org.ietf.jgss.**
-dontwarn org.newsclub.net.unix.**
