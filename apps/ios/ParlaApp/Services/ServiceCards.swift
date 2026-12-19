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
    private let sections: SignInSections

    /// The core splits the services and names the default; this only maps them.
    init(sections: SignInSections) {
        self.sections = sections
        available = sections.available.map(ServiceCard.init)
        planned = sections.planned.map(ServiceCard.init)
        selectedID = sections.defaultId
    }

    var selected: ServiceCard? { available.first { $0.id == selectedID } }

    /// Picks a service. The core decides: a planned or unknown id changes nothing.
    mutating func select(_ id: String) {
        selectedID = signInSelection(sections: sections, current: selectedID, picked: id)
    }

    func isSelected(_ card: ServiceCard) -> Bool { card.id == selectedID }
}
