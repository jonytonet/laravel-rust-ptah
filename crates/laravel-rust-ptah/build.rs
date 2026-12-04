fn main() {
    println!("cargo::rerun-if-changed=database/migrations");
    println!("cargo::rerun-if-changed=database/auth_migrations");
    println!("cargo::rerun-if-changed=database/menu_migrations");
    println!("cargo::rerun-if-changed=database/company_migrations");
    println!("cargo::rerun-if-changed=database/permission_migrations");
    println!("cargo::rerun-if-changed=database/notification_migrations");
    println!("cargo::rerun-if-changed=database/ai_migrations");
    println!("cargo::rerun-if-changed=resources/views");
    println!("cargo::rerun-if-changed=public");
}
