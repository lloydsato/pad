mod station;
mod tide;

use station::Station;

fn main() {
    let station = Station::named("Norderney");
    for tide in tide::turns(&station, &station.sample_day()) {
        println!("{}: {} ({:+.2} m)", station.name, tide.label(), tide.level);
    }
}
