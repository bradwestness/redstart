# Keep JNA & Mozilla UniFFI generated FFI bindings intact under R8 minification.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class uniffi.redstart_core.** { *; }
-dontwarn java.awt.**
-dontwarn javax.swing.**
-dontwarn com.sun.jna.**

# Preserve native JNI methods across all packages.
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
