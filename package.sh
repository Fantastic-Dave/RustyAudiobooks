#!/bin/bash
# Builds a signed APK. PLATFORM_JAR: android.jar for API 35; RES_JAR: one your aapt2 can read; D8: the d8 command.
set -e
cd "$(dirname "$0")"
PLATFORM_JAR=${PLATFORM_JAR:-/home/claude/ref/plat/android-35/android.jar}; RES_JAR=${RES_JAR:-/home/claude/ref/plat/android-34/android.jar}; D8=${D8:-/home/claude/atc/sdk/build-tools/35.0.0/d8}
KEYSTORE=${KEYSTORE:-android/foredge-test.jks}; KEYPASS=${KEYPASS:-foredge-test}
W=target/apk; rm -rf $W; mkdir -p $W/cls $W/lib/arm64-v8a
aapt2 compile --dir android/res -o $W/res.zip
aapt2 link -o $W/base.apk -I $RES_JAR --manifest android/AndroidManifest.xml --java $W/gen --min-sdk-version 29 --target-sdk-version 35 $W/res.zip
javac -nowarn --release 11 -cp $PLATFORM_JAR -d $W/cls $(find android/java $W/gen -name '*.java') 2>&1 | grep -v 'Picked\|^Note' || true
$D8 --release --min-api 29 --lib $PLATFORM_JAR --output $W $(find $W/cls -name '*.class') 2>&1 | grep -v Picked || true
cp target/aarch64-linux-android/release/librustyaudiobooks.so $W/lib/arm64-v8a/
(cd $W && zip -q9 base.apk classes.dex lib/arm64-v8a/librustyaudiobooks.so)
zipalign -f 4 $W/base.apk $W/aligned.apk
apksigner sign --ks "$KEYSTORE" --ks-pass "pass:$KEYPASS" --min-sdk-version 29 --v2-signing-enabled true --v3-signing-enabled true --out $W/RustyAudiobooks.apk $W/aligned.apk 2>&1 | grep -v Picked || true
ls -la $W/RustyAudiobooks.apk
