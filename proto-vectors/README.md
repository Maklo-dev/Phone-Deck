# Protocol vectors

Golden wire messages shared by both ends of the protocol. Each `.bin` is a full frame:
`u32 LE length` + postcard body.

- Generated and guarded by `crates/proto/tests/vectors.rs`: `cargo test -p deck-proto` fails if the
  Rust encoding no longer matches these files.
- Used by `android/app/src/test/java/dev/maklo/phonedeck/ProtoVectorsTest.kt`: the app must decode
  every `server_*` file to the expected values and encode every `client_*` file byte for byte.

After an intentional protocol change:

```powershell
$env:UPDATE_VECTORS = "1"; cargo test -p deck-proto; Remove-Item Env:UPDATE_VECTORS
cd android; .\gradlew.bat testDebugUnitTest
```

Fix the Kotlin side until its tests pass, and commit the new vectors with both changes.
