import Foundation

/// Canonical shared chat receipt; uncertainty is never silently converted to pending.
public enum DeliveryReceiptState: String, Sendable, Codable, Equatable {
    case stored = "stored"
    case pending = "pending"
    case delivered = "delivered"
    case consumed = "consumed"
    case unverifiedFallback = "unverifiedFallback"
    case deliveryUncertain = "deliveryUncertain"
    case deliveryRejected = "deliveryRejected"
    case deliveryMixed = "deliveryMixed"
}
