import Foundation
import ParlaKit

/// One service on "Choose where you chat", mapped from the core's `SignInOption`.
struct ServiceCard: Identifiable, Equatable {
    let id: String
    let name: String
    let initials: String
    let description: String
    let available: Bool
    let capabilities: [String]

    init(_ option: SignInOption) {
        id = option.id
        name = option.name
        initials = option.initials
        description = option.description
        available = option.available
        capabilities = option.capabilities
    }
}

/// The state of the Choose service screen: what can be picked and what is picked.
struct ServiceSelection: Equatable {
    let available: [ServiceCard]
    let planned: [ServiceCard]
    private(set) var selectedID: String?

    init(options: [SignInOption]) {
        let cards = options.map(ServiceCard.init)
        available = cards.filter(\.available)
        planned = cards.filter { !$0.available }
        selectedID = available.first?.id
    }

    var selected: ServiceCard? { available.first { $0.id == selectedID } }

    /// Picks a service. A planned or unknown id changes nothing.
    mutating func select(_ id: String) {
        if available.contains(where: { $0.id == id }) {
            selectedID = id
        }
    }

    func isSelected(_ card: ServiceCard) -> Bool { card.id == selectedID }
}
