import Foundation

/// Holds one pending wait and cancels it when it is replaced, cancelled or the
/// owner goes away. No repeating timer: the owner schedules the next deadline
/// from the view its pull returns.
final class OneShotTimer: @unchecked Sendable {
    var task: Task<Void, Never>?

    func cancel() {
        task?.cancel()
        task = nil
    }

    deinit { task?.cancel() }
}
