import Foundation
import GrouseCore

// This device's roam identity and the peers the user saved.
//
// Pairing is two-way: the host must accept THIS device's card (`roam peers accept` on
// the host) before a dial succeeds, and this device dials the HOST's card. So the app
// shows the device card, and remembers the host cards so peers re-dial at launch.
//
// One identity, owned by the core: the core reads `<cacheDir>/roam_identity` at dial
// time (Core::roam_identity) and generates it there if absent. This file reads the same
// path, and creates it first when the pairing screen needs a key before any dial. Android
// keeps a second copy in its own store and must seed the core's file before each dial
// (ConnectionManager.seedRoamIdentity); a mismatch there made a host accept a key the
// core never dialed with. Reading the core's file avoids the second copy entirely.

enum RoamIdentity {
    static var path: String {
        (CoreBridge.cacheDir as NSString).appendingPathComponent("roam_identity")
    }

    /// The device secret (base64), creating it if absent. nil when the path is not a
    /// regular file (a planted symlink is never followed) or cannot be written.
    static func ensureSecret() -> String? {
        let fm = FileManager.default
        if let attrs = try? fm.attributesOfItem(atPath: path) {
            guard attrs[.type] as? FileAttributeType == .typeRegular else {
                NSLog("grouse.roam: identity path is not a regular file; refusing to use it")
                return nil
            }
            try? fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: path)
            if let existing = try? String(contentsOfFile: path, encoding: .utf8) {
                let trimmed = existing.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty { return trimmed }
            }
        }
        let secret = identityGenerate()
        guard writePrivate(secret, to: path) else {
            NSLog("grouse.roam: could not write the identity file")
            return nil
        }
        NSLog("grouse.roam: generated a new device identity")
        return secret
    }

    /// Hex public key — what the host sees in `peers list`.
    static func publicKey() -> String? {
        guard let secret = ensureSecret() else { return nil }
        return try? identityPublicKey(secretB64: secret)
    }

    /// This device's shareable card. Same payload as Android and the desktop:
    /// base64url (no padding) of {"version":1,"endpoint_id":"<hex>","relay_urls":[]}.
    static func deviceCard() -> String? {
        guard let key = publicKey(), !key.isEmpty else { return nil }
        let json = "{\"version\":1,\"endpoint_id\":\"\(key)\",\"relay_urls\":[]}"
        let b64 = Data(json.utf8).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return "goose+roam://" + b64
    }

    /// 0600 from creation, written to an unguessable temp name in the same directory and
    /// renamed over the target, so a crash never leaves a truncated secret.
    private static func writePrivate(_ text: String, to target: String) -> Bool {
        let dir = (target as NSString).deletingLastPathComponent
        let temp = (dir as NSString).appendingPathComponent(".roam_identity.tmp-\(UUID().uuidString)")
        guard FileManager.default.createFile(atPath: temp, contents: Data(text.utf8),
                                             attributes: [.posixPermissions: 0o600]) else { return false }
        guard rename(temp, target) == 0 else {
            try? FileManager.default.removeItem(atPath: temp)
            return false
        }
        return true
    }
}

/// Saved host cards by peer label. A card names the host's endpoint; on its own it
/// grants nothing (the host still has to have accepted this device).
enum RoamPeerStore {
    private static let key = "roamPeers"

    static func load() -> [String: String] {
        UserDefaults.standard.dictionary(forKey: key) as? [String: String] ?? [:]
    }

    static func save(_ peers: [String: String]) {
        UserDefaults.standard.set(peers, forKey: key)
    }
}

enum RoamCard {
    /// nil when `card` decodes as a connection card, else the reason it does not.
    static func problem(_ card: String) -> String? {
        do {
            _ = try cardFingerprint(card: card)
            return nil
        } catch let RoamError.Message(message) {
            return message
        } catch {
            return error.localizedDescription
        }
    }
}
